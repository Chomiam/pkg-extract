//! Ouverture d'un fichier .pkg PS4 : en-tête, table d'entrées, clés, image PFS.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::{Context, Result, anyhow, bail};

use crate::bytes::{cstr, u32be, u64be};
use crate::crypto;
use crate::io::{FileSource, ReadAt, Source, SubSource, XTS_SECTOR, XtsSource};
use crate::names;
use crate::pfs::{Pfs, PfsHeader, PfscSource, Tree};
use crate::sfo::Sfo;

pub const ENTRY_KEYS: u32 = 0x0010;
pub const IMAGE_KEY: u32 = 0x0020;
pub const ENTRY_NAMES: u32 = 0x0200;
pub const PARAM_SFO: u32 = 0x1000;
pub const ICON0_PNG: u32 = 0x1200;

pub const CONTENT_TYPE_GD: u32 = 0x1A;
pub const CONTENT_TYPE_AC: u32 = 0x1B;
pub const CONTENT_TYPE_AL: u32 = 0x1C;
pub const CONTENT_TYPE_DP: u32 = 0x1E;

pub const FLAG_FIRST_PATCH: u32 = 0x0010_0000;
pub const FLAG_SUBSEQUENT_PATCH: u32 = 0x4000_0000;
pub const FLAG_DELTA_PATCH: u32 = 0x4100_0000;
pub const FLAG_CUMULATIVE_PATCH: u32 = 0x6000_0000;

/// Bit des pfs_flags indiquant la nouvelle dérivation de clé XTS.
const PFS_FLAG_NEW_CRYPT: u64 = 0x2000_0000_0000_0000;

#[derive(Clone, Debug)]
pub struct PkgEntry {
    pub id: u32,
    pub name_offset: u32,
    pub flags1: u32,
    pub flags2: u32,
    pub offset: u32,
    pub size: u32,
    /// Les 32 octets bruts de l'entrée (servent au calcul de la clé de déchiffrement).
    pub raw: [u8; 32],
}

impl PkgEntry {
    pub fn encrypted(&self) -> bool {
        self.flags1 & 0x8000_0000 != 0
    }
    pub fn key_index(&self) -> u32 {
        (self.flags2 & 0xF000) >> 12
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PkgKind {
    Game,
    Update,
    Dlc,
    Other,
}

impl PkgKind {
    pub fn label(self) -> &'static str {
        match self {
            PkgKind::Game => "Jeu",
            PkgKind::Update => "Mise à jour",
            PkgKind::Dlc => "DLC",
            PkgKind::Other => "Autre",
        }
    }
}

pub struct Package {
    pub path: PathBuf,
    pub file_size: u64,
    src: Source,
    pub pkg_type: u32,
    pub content_id: String,
    pub drm_type: u32,
    pub content_type: u32,
    pub content_flags: u32,
    pub pfs_offset: u64,
    pub pfs_size: u64,
    pub pfs_flags: u64,
    /// `None` si le PKG ne contient pas d'image PFS.
    pub pfs_encrypted: Option<bool>,
    pub entries: Vec<PkgEntry>,
    names: Vec<u8>,
    pub sfo: Option<Sfo>,
    pub icon_png: Option<Vec<u8>>,
    dk3: Option<[u8; 32]>,
    ekpfs: Option<[u8; 32]>,
}

impl std::fmt::Debug for Package {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Package").field("path", &self.path).field("content_id", &self.content_id).finish()
    }
}

/// Le système de fichiers interne d'un PKG, prêt à être extrait.
pub struct ImageFs {
    pub pfs: Pfs,
    pub tree: Tree,
}

impl Package {
    pub fn open(path: &Path) -> Result<Self> {
        let fs = FileSource::open(path).with_context(|| format!("ouverture de {}", path.display()))?;
        let file_size = fs.len();
        let src: Source = Arc::new(fs);
        if file_size < 0x1000 {
            bail!("fichier trop petit pour être un PKG");
        }
        let mut h = vec![0u8; 0x1000];
        src.read_at(0, &mut h)?;
        match &h[0..4] {
            b"\x7FCNT" => {}
            b"\x7FPKG" => bail!("PKG PS3 / PS Vita / PSP — pas un PKG PS4"),
            _ => bail!("signature PKG PS4 absente"),
        }
        let entry_count = u32be(&h, 0x10) as usize;
        let table_off = u32be(&h, 0x18) as u64;
        if entry_count > 100_000 || table_off + entry_count as u64 * 32 > file_size {
            bail!("table d'entrées PKG invalide");
        }
        let mut table = vec![0u8; entry_count * 32];
        src.read_at(table_off, &mut table)?;
        let entries: Vec<PkgEntry> = table
            .chunks_exact(32)
            .map(|e| PkgEntry {
                id: u32be(e, 0),
                name_offset: u32be(e, 4),
                flags1: u32be(e, 8),
                flags2: u32be(e, 12),
                offset: u32be(e, 16),
                size: u32be(e, 20),
                raw: e.try_into().unwrap(),
            })
            .collect();

        let pfs_offset = u64be(&h, 0x410);
        let pfs_size = u64be(&h, 0x418);
        let mut pkg = Package {
            path: path.to_path_buf(),
            file_size,
            src,
            pkg_type: u32be(&h, 0x04),
            content_id: cstr(&h[0x40..0x64]),
            drm_type: u32be(&h, 0x70),
            content_type: u32be(&h, 0x74),
            content_flags: u32be(&h, 0x78),
            pfs_offset,
            pfs_size,
            pfs_flags: u64be(&h, 0x408),
            pfs_encrypted: None,
            entries,
            names: Vec::new(),
            sfo: None,
            icon_png: None,
            dk3: None,
            ekpfs: None,
        };
        pkg.load_keys();
        if let Some(e) = pkg.entry(ENTRY_NAMES) {
            pkg.names = pkg.read_entry(&e).map(|(d, _)| d).unwrap_or_default();
        }
        if let Some(e) = pkg.entry(PARAM_SFO) {
            pkg.sfo = pkg.read_entry(&e).ok().and_then(|(d, _)| Sfo::parse(&d).ok());
        }
        if let Some(e) = pkg.entry(ICON0_PNG) {
            pkg.icon_png = pkg.read_entry(&e).ok().map(|(d, _)| d);
        }
        if pfs_size > 0 && pfs_offset > 0 && pfs_offset + 0x400 <= file_size {
            let raw = SubSource::new(pkg.src.clone(), pfs_offset);
            pkg.pfs_encrypted = PfsHeader::read(&raw).ok().map(|h| h.encrypted());
        }
        Ok(pkg)
    }

    fn entry(&self, id: u32) -> Option<PkgEntry> {
        self.entries.iter().find(|e| e.id == id).cloned()
    }

    fn read_raw(&self, e: &PkgEntry, len: u64) -> Result<Vec<u8>> {
        let off = e.offset as u64;
        let len = len.min(self.file_size.saturating_sub(off));
        let mut d = vec![0u8; len as usize];
        self.src.read_at(off, &mut d)?;
        Ok(d)
    }

    /// Dérive dk3 puis l'EKPFS (uniquement possible pour les fake PKG).
    fn load_keys(&mut self) {
        let Some(keys) = self.entry(ENTRY_KEYS) else { return };
        let Ok(kd) = self.read_raw(&keys, 2048) else { return };
        if kd.len() < 2048 {
            return;
        }
        // seed (32) | 7 digests (32) | 7 clés RSA (256)
        let digest = |i: usize| &kd[32 + 32 * i..64 + 32 * i];
        let key = |i: usize| &kd[256 + 256 * i..512 + 256 * i];
        // La validité de dk3 est confirmée plus bas par le digest de l'EKPFS.
        let Some(dk3) = crypto::decrypt_dk3(key(3)) else { return };
        self.dk3 = Some(dk3);

        let Some(img) = self.entry(IMAGE_KEY) else { return };
        let Ok(mut ik) = self.read_raw(&img, 256) else { return };
        if ik.len() < 256 {
            return;
        }
        crypto::aes_cbc_decrypt_ivkey(&crypto::entry_ivkey(&img.raw, &dk3), &mut ik);
        if let Some(ekpfs) = crypto::decrypt_ekpfs(&ik)
            && crypto::key_digest_matches(&ekpfs, digest(1))
        {
            self.ekpfs = Some(ekpfs);
        }
    }

    /// Lit une entrée, déchiffrée si possible. Le booléen indique si elle est restée chiffrée.
    pub fn read_entry(&self, e: &PkgEntry) -> Result<(Vec<u8>, bool)> {
        if !e.encrypted() {
            return Ok((self.read_raw(e, e.size as u64)?, false));
        }
        match self.dk3 {
            Some(dk3) if e.key_index() == 3 => {
                let mut d = self.read_raw(e, (e.size as u64).div_ceil(16) * 16)?;
                crypto::aes_cbc_decrypt_ivkey(&crypto::entry_ivkey(&e.raw, &dk3), &mut d);
                d.truncate(e.size as usize);
                Ok((d, false))
            }
            _ => Ok((self.read_raw(e, e.size as u64)?, true)),
        }
    }

    /// Chemin (relatif à sce_sys/) sous lequel écrire une entrée, ou `None` si c'est une entrée interne.
    pub fn sce_sys_name(&self, e: &PkgEntry) -> Option<String> {
        if names::is_internal_entry(e.id) {
            return None;
        }
        if let Some(n) = names::entry_file_name(e.id) {
            return Some(n);
        }
        if e.name_offset > 0
            && let Some(b) = self.names.get(e.name_offset as usize..)
        {
            let n = cstr(b);
            if crate::bytes::is_safe_relative(&n) {
                return Some(n);
            }
        }
        Some(format!("_entries/{:08X}.bin", e.id))
    }

    // ---- Métadonnées -------------------------------------------------------------------

    pub fn sfo_str(&self, key: &str) -> Option<&str> {
        self.sfo.as_ref()?.str(key)
    }

    pub fn title(&self) -> String {
        self.sfo_str("TITLE")
            .map(str::to_string)
            .unwrap_or_else(|| self.path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default())
    }

    /// CUSA00242…
    pub fn title_id(&self) -> String {
        self.sfo_str("TITLE_ID")
            .map(str::to_string)
            .or_else(|| self.content_id.get(7..16).map(str::to_string))
            .unwrap_or_else(|| "INCONNU".into())
    }

    /// Partie finale du Content ID (label du DLC : « NECROMANCER00003 »).
    pub fn content_label(&self) -> String {
        self.content_id.get(20..).unwrap_or(&self.content_id).to_string()
    }

    pub fn category(&self) -> Option<&str> {
        self.sfo_str("CATEGORY")
    }

    pub fn version(&self) -> String {
        let v = match self.kind() {
            PkgKind::Dlc => self.sfo_str("VERSION").or(self.sfo_str("APP_VER")),
            _ => self.sfo_str("APP_VER").or(self.sfo_str("VERSION")),
        };
        v.unwrap_or("?").to_string()
    }

    /// Version numérique pour le tri (« 01.47 » → 147).
    pub fn version_key(&self) -> u32 {
        let v = self.version();
        let mut it = v.split('.').map(|p| p.trim().parse::<u32>().unwrap_or(0));
        it.next().unwrap_or(0) * 100 + it.next().unwrap_or(0)
    }

    pub fn kind(&self) -> PkgKind {
        if let Some(cat) = self.category() {
            match cat {
                "gp" => return PkgKind::Update,
                "ac" => return PkgKind::Dlc,
                c if c.starts_with("gd") || c == "gc" => return PkgKind::Game,
                _ => {}
            }
        }
        match self.content_type {
            CONTENT_TYPE_AC | CONTENT_TYPE_AL => PkgKind::Dlc,
            CONTENT_TYPE_DP => PkgKind::Update,
            CONTENT_TYPE_GD if self.content_flags & (FLAG_FIRST_PATCH | FLAG_SUBSEQUENT_PATCH) != 0 => {
                PkgKind::Update
            }
            CONTENT_TYPE_GD => PkgKind::Game,
            _ => PkgKind::Other,
        }
    }

    pub fn is_delta_patch(&self) -> bool {
        self.content_flags & FLAG_DELTA_PATCH == FLAG_DELTA_PATCH
    }

    pub fn is_fake(&self) -> bool {
        self.ekpfs.is_some()
    }

    /// Vrai si le contenu (image PFS) peut être déchiffré.
    pub fn can_extract(&self) -> bool {
        match self.pfs_encrypted {
            Some(true) => self.ekpfs.is_some(),
            Some(false) => true,
            None => self.pfs_size == 0, // pas d'image : seulement sce_sys
        }
    }

    pub fn status_text(&self) -> String {
        if self.pfs_size == 0 {
            "Licence seule (pas de données)".into()
        } else if !self.can_extract() {
            "PKG officiel : non déchiffrable".into()
        } else if self.is_delta_patch() {
            "fpkg ✓ (patch delta)".into()
        } else {
            "fpkg ✓ prêt".into()
        }
    }

    // ---- Image PFS ---------------------------------------------------------------------

    /// Ouvre l'image PFS externe puis le PFS interne (pfs_image.dat) et liste ses fichiers.
    pub fn open_image(&self) -> Result<ImageFs> {
        if self.pfs_size == 0 || self.pfs_offset == 0 {
            bail!("ce PKG ne contient pas d'image PFS");
        }
        let raw: Source = Arc::new(SubSource::new(self.src.clone(), self.pfs_offset));
        let hdr = PfsHeader::read(&*raw).context("PFS externe")?;
        let outer_src: Source = if hdr.encrypted() {
            let ekpfs = self.ekpfs.ok_or_else(|| {
                anyhow!("PKG officiel (retail) : la clé EKPFS est inconnue, seuls les fake PKG (fpkg) sont déchiffrables")
            })?;
            let (tweak, data) = crypto::pfs_xts_keys(&ekpfs, &hdr.seed, self.pfs_flags & PFS_FLAG_NEW_CRYPT != 0);
            Arc::new(XtsSource::new(raw, &tweak, &data, hdr.block_size / XTS_SECTOR))
        } else {
            raw
        };
        let outer = Pfs::open(outer_src.clone(), hdr).context("PFS externe")?;

        // pfs_image.dat contient le vrai système de fichiers (souvent compressé en PFSC).
        let located = outer
            .uroot()
            .and_then(|root| outer.find(root, "pfs_image.dat"))
            .ok()
            .flatten()
            .filter(|d| !d.is_dir());
        let image: Source = match located {
            Some(d) => outer.open_file(d.ino).context("ouverture de pfs_image.dat")?.0,
            None => Arc::new(SubSource::new(outer_src.clone(), scan_for_pfsc(&*outer_src, self.pfs_size)?)),
        };
        let mut magic = [0u8; 4];
        image.read_at(0, &mut magic)?;
        let inner_src: Source = if &magic == b"PFSC" { Arc::new(PfscSource::new(image)?) } else { image };
        let ihdr = PfsHeader::read(&*inner_src).context("PFS interne")?;
        let pfs = Pfs::open(inner_src, ihdr).context("PFS interne")?;
        let root = pfs.uroot()?;
        let tree = pfs.walk(root)?;
        Ok(ImageFs { pfs, tree })
    }
}

/// Repli : cherche l'en-tête PFSC dans l'image externe (alignement 64 Kio).
fn scan_for_pfsc(src: &dyn ReadAt, size: u64) -> Result<u64> {
    let mut m = [0u8; 4];
    let limit = size.min(1 << 30);
    let mut off = 0x10000;
    while off + 4 <= limit {
        if src.read_at(off, &mut m).is_ok() && &m == b"PFSC" {
            return Ok(off);
        }
        off += 0x10000;
    }
    bail!("pfs_image.dat introuvable dans l'image PFS")
}
