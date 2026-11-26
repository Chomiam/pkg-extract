//! Système de fichiers PFS (PlayStation File System) et conteneur compressé PFSC.

use std::{
    collections::HashSet,
    io::{self, Read},
    sync::{Arc, Mutex},
};

use anyhow::{Context, Result, bail};
use flate2::read::DeflateDecoder;

use crate::bytes::{i32le, i64le, u16le, u32le, u64le};
use crate::io::{BlockListSource, ReadAt, Source, SubSource};

pub const PFS_MAGIC: u64 = 20130315;
pub const MODE_SIGNED: u16 = 0x1;
pub const MODE_64BIT: u16 = 0x2;
pub const MODE_ENCRYPTED: u16 = 0x4;
pub const INODE_COMPRESSED: u32 = 0x1;

const DIRENT_FILE: u32 = 2;
const DIRENT_DIR: u32 = 3;

/// Superbloc PFS (toujours en clair, dans le premier bloc).
#[derive(Clone, Debug)]
pub struct PfsHeader {
    pub mode: u16,
    pub block_size: u64,
    pub dinode_count: u64,
    pub dinode_block_count: u64,
    /// Nombre de blocs d'indirection de la table d'inodes à sauter.
    pub inode_table_indirect: u64,
    pub seed: [u8; 16],
}

impl PfsHeader {
    pub fn read(src: &dyn ReadAt) -> Result<Self> {
        let mut b = vec![0u8; 0x400];
        src.read_at(0, &mut b).context("lecture du superbloc PFS")?;
        let version = u64le(&b, 0x00);
        let magic = u64le(&b, 0x08);
        if version != 1 || magic != PFS_MAGIC {
            bail!("superbloc PFS invalide (version {version}, magic {magic}) — mauvaise clé ?");
        }
        let block_size = u32le(&b, 0x20) as u64;
        if !(0x1000..=0x10_0000).contains(&block_size) || !block_size.is_power_of_two() {
            bail!("taille de bloc PFS invalide : {block_size:#x}");
        }
        // Le superbloc embarque un inode S64 (à 0x50) décrivant la table d'inodes ;
        // ses blocs indirects précèdent la table elle-même.
        let inode_table_indirect = (0..5).filter(|k| i64le(&b, 0x50 + 0x248 + 40 * k + 32) > 0).count() as u64;
        Ok(Self {
            mode: u16le(&b, 0x1C),
            block_size,
            dinode_count: u64le(&b, 0x30),
            dinode_block_count: u64le(&b, 0x40),
            inode_table_indirect,
            seed: b[0x370..0x380].try_into().unwrap(),
        })
    }
    pub fn signed(&self) -> bool {
        self.mode & MODE_SIGNED != 0
    }
    pub fn encrypted(&self) -> bool {
        self.mode & MODE_ENCRYPTED != 0
    }
    pub fn is_64bit(&self) -> bool {
        self.mode & MODE_64BIT != 0
    }
}

#[derive(Clone, Debug, Default)]
pub struct Inode {
    pub mode: u16,
    pub flags: u32,
    pub size: u64,
    pub size_compressed: u64,
    pub blocks: u32,
    pub db: [i64; 12],
    pub ib: [i64; 5],
}

impl Inode {
    fn parse(b: &[u8], signed: bool) -> Self {
        let mut ino = Inode {
            mode: u16le(b, 0x00),
            flags: u32le(b, 0x04),
            size: u64le(b, 0x08),
            size_compressed: u64le(b, 0x10),
            blocks: u32le(b, 0x60),
            ..Default::default()
        };
        for i in 0..12 {
            ino.db[i] = if signed { i32le(b, 0x64 + 36 * i + 32) } else { i32le(b, 0x64 + 4 * i) } as i64;
        }
        for i in 0..5 {
            ino.ib[i] = if signed { i32le(b, 0x64 + 432 + 36 * i + 32) } else { i32le(b, 0x94 + 4 * i) } as i64;
        }
        ino
    }
}

#[derive(Clone, Debug)]
pub struct Dirent {
    pub ino: u32,
    pub kind: u32,
    pub name: String,
}

impl Dirent {
    pub fn is_dir(&self) -> bool {
        self.kind == DIRENT_DIR
    }
}

#[derive(Clone, Debug)]
pub struct PfsFile {
    /// Chemin relatif, séparé par des `/`.
    pub path: String,
    pub ino: u32,
    pub size: u64,
}

#[derive(Clone, Debug, Default)]
pub struct Tree {
    pub dirs: Vec<String>,
    pub files: Vec<PfsFile>,
    /// Entrées ignorées (noms dangereux, boucles…).
    pub skipped: Vec<String>,
}

pub struct Pfs {
    src: Source,
    pub hdr: PfsHeader,
    pub inodes: Vec<Inode>,
}

impl Pfs {
    pub fn open(src: Source, hdr: PfsHeader) -> Result<Self> {
        if hdr.is_64bit() {
            bail!("PFS 64 bits non supporté");
        }
        let isz = if hdr.signed() { 0x2C8 } else { 0xA8 };
        let bs = hdr.block_size;
        let per_block = bs as usize / isz;
        let count = hdr.dinode_count as usize;
        if count == 0 || count > 50_000_000 {
            bail!("nombre d'inodes PFS invalide : {count}");
        }
        let mut inodes = Vec::with_capacity(count);
        let start = bs * (1 + hdr.inode_table_indirect);
        let mut buf = vec![0u8; bs as usize];
        for i in 0..hdr.dinode_block_count {
            if inodes.len() >= count {
                break;
            }
            src.read_at(start + i * bs, &mut buf).context("lecture de la table d'inodes")?;
            for j in 0..per_block {
                if inodes.len() >= count {
                    break;
                }
                inodes.push(Inode::parse(&buf[j * isz..(j + 1) * isz], hdr.signed()));
            }
        }
        Ok(Self { src, hdr, inodes })
    }

    pub fn inode(&self, ino: u32) -> Result<&Inode> {
        self.inodes.get(ino as usize).with_context(|| format!("inode {ino} hors limites"))
    }

    fn read_block(&self, blk: i64) -> Result<Vec<u8>> {
        if blk <= 0 {
            bail!("pointeur de bloc invalide : {blk}");
        }
        let mut b = vec![0u8; self.hdr.block_size as usize];
        self.src.read_at(blk as u64 * self.hdr.block_size, &mut b)?;
        Ok(b)
    }

    /// Liste des blocs physiques occupés par un inode.
    pub fn block_list(&self, ino: &Inode) -> Result<Vec<u64>> {
        let n = ino.blocks as usize;
        if n == 0 {
            return Ok(Vec::new());
        }
        if ino.db[0] < 0 {
            bail!("inode corrompu (premier bloc {})", ino.db[0]);
        }
        let start = ino.db[0] as u64;
        // Les images non signées sont toujours contiguës ; les signées aussi la plupart du temps.
        if n == 1 || !self.hdr.signed() || ino.db[1] == -1 {
            return Ok((0..n as u64).map(|i| start + i).collect());
        }
        let mut v: Vec<u64> = ino.db.iter().take(n.min(12)).map(|&b| b as u64).collect();
        let per = self.hdr.block_size as usize / 36; // (signature 32 o + pointeur 4 o)
        if v.len() < n {
            let l1 = self.read_block(ino.ib[0])?;
            for i in 0..per.min(n - v.len()) {
                v.push(i32le(&l1, i * 36 + 32) as u64);
            }
        }
        if v.len() < n {
            let l1 = self.read_block(ino.ib[1])?;
            let mut j = 0;
            while v.len() < n && j < per {
                let l2 = self.read_block(i32le(&l1, j * 36 + 32) as i64)?;
                for i in 0..per.min(n - v.len()) {
                    v.push(i32le(&l2, i * 36 + 32) as u64);
                }
                j += 1;
            }
        }
        if v.len() < n {
            bail!("fichier PFS trop grand (triple indirection non gérée)");
        }
        Ok(v)
    }

    /// Ouvre le contenu d'un fichier ; renvoie la source et sa taille réelle.
    /// Les fichiers marqués compressés (PFSC) sont décompressés à la volée.
    pub fn open_file(&self, ino_n: u32) -> Result<(Source, u64)> {
        let ino = self.inode(ino_n)?;
        let blocks = self.block_list(ino)?;
        let bs = self.hdr.block_size;
        let contiguous = blocks.windows(2).all(|w| w[1] == w[0] + 1);
        let src: Source = if contiguous {
            Arc::new(SubSource::new(self.src.clone(), blocks.first().copied().unwrap_or(0) * bs))
        } else {
            Arc::new(BlockListSource::new(self.src.clone(), bs, blocks))
        };
        if ino.flags & INODE_COMPRESSED != 0 && ino.blocks != 0 {
            let mut m = [0u8; 4];
            src.read_at(0, &mut m)?;
            if &m == b"PFSC" {
                let pfsc = PfscSource::new(src)?;
                let len = ino.size.max(ino.size_compressed).min(pfsc.data_len());
                return Ok((Arc::new(pfsc), len));
            }
        }
        Ok((src, ino.size))
    }

    pub fn read_dir(&self, ino_n: u32) -> Result<Vec<Dirent>> {
        let ino = self.inode(ino_n)?;
        let blocks = self.block_list(ino)?;
        let bs = self.hdr.block_size as usize;
        let mut out = Vec::new();
        let mut buf = vec![0u8; bs];
        for b in blocks {
            self.src.read_at(b * bs as u64, &mut buf)?;
            let mut pos = 0usize;
            while pos + 16 <= bs {
                let ino = u32le(&buf, pos);
                let kind = u32le(&buf, pos + 4);
                let namelen = u32le(&buf, pos + 8) as usize;
                let entsize = u32le(&buf, pos + 12) as usize;
                if entsize < 16 || pos + 16 + namelen > bs {
                    break;
                }
                if kind == DIRENT_FILE || kind == DIRENT_DIR {
                    let name = crate::bytes::cstr(&buf[pos + 16..pos + 16 + namelen]);
                    out.push(Dirent { ino, kind, name });
                }
                pos += entsize;
            }
        }
        Ok(out)
    }

    pub fn find(&self, dir: u32, name: &str) -> Result<Option<Dirent>> {
        Ok(self.read_dir(dir)?.into_iter().find(|d| d.name == name))
    }

    /// Inode de `uroot` (racine visible) ; à défaut, le superroot.
    pub fn uroot(&self) -> Result<u32> {
        Ok(match self.find(0, "uroot")? {
            Some(d) if d.is_dir() => d.ino,
            _ => 0,
        })
    }

    /// Parcourt récursivement un dossier.
    pub fn walk(&self, root: u32) -> Result<Tree> {
        let mut tree = Tree::default();
        let mut seen = HashSet::from([root]);
        let mut stack = vec![(root, String::new())];
        while let Some((dir, prefix)) = stack.pop() {
            for d in self.read_dir(dir)? {
                let path = if prefix.is_empty() { d.name.clone() } else { format!("{prefix}/{}", d.name) };
                if !crate::bytes::is_safe_relative(&path) {
                    tree.skipped.push(path);
                    continue;
                }
                if d.is_dir() {
                    if seen.insert(d.ino) {
                        tree.dirs.push(path.clone());
                        stack.push((d.ino, path));
                    } else {
                        tree.skipped.push(path);
                    }
                } else {
                    let size = self.inode(d.ino)?.size;
                    tree.files.push(PfsFile { path, ino: d.ino, size });
                }
            }
        }
        tree.dirs.sort();
        Ok(tree)
    }
}

/// Conteneur PFSC : blocs (64 Kio) compressés individuellement en zlib.
pub struct PfscSource {
    inner: Source,
    block_size: u64,
    map: Vec<u64>,
    data_len: u64,
    cache: Mutex<Option<(u64, Arc<Vec<u8>>)>>,
}

impl PfscSource {
    pub fn new(inner: Source) -> Result<Self> {
        let mut h = [0u8; 0x30];
        inner.read_at(0, &mut h)?;
        if &h[0..4] != b"PFSC" {
            bail!("conteneur PFSC introuvable");
        }
        let block_size = u64le(&h, 0x10);
        let offsets = u64le(&h, 0x18);
        let data_len = u64le(&h, 0x28);
        if block_size == 0 || block_size > 0x100_0000 {
            bail!("taille de bloc PFSC invalide : {block_size:#x}");
        }
        let n = data_len.div_ceil(block_size);
        let mut raw = vec![0u8; ((n + 1) * 8) as usize];
        inner.read_at(offsets, &mut raw).context("lecture de la table des secteurs PFSC")?;
        let map = raw.chunks_exact(8).map(|c| u64::from_le_bytes(c.try_into().unwrap())).collect();
        Ok(Self { inner, block_size, map, data_len, cache: Mutex::new(None) })
    }

    pub fn data_len(&self) -> u64 {
        self.data_len
    }

    fn decode_block(&self, idx: u64, out: &mut [u8]) -> io::Result<()> {
        let bad = || io::Error::new(io::ErrorKind::InvalidData, "table de secteurs PFSC corrompue");
        let s = *self.map.get(idx as usize).ok_or_else(bad)?;
        let e = *self.map.get(idx as usize + 1).ok_or_else(bad)?;
        let sz = e.checked_sub(s).ok_or_else(bad)?;
        if sz == self.block_size {
            return self.inner.read_at(s, out);
        }
        if sz > self.block_size || sz < 2 {
            out.fill(0);
            return Ok(());
        }
        let mut comp = vec![0u8; sz as usize];
        self.inner.read_at(s, &mut comp)?;
        // Flux zlib : on saute l'en-tête de 2 octets et on lit le deflate brut.
        let mut dec = DeflateDecoder::new(&comp[2..]);
        let mut filled = 0;
        while filled < out.len() {
            let k = dec.read(&mut out[filled..])?;
            if k == 0 {
                break;
            }
            filled += k;
        }
        out[filled..].fill(0);
        Ok(())
    }

    fn cached_block(&self, idx: u64) -> io::Result<Arc<Vec<u8>>> {
        if let Some((i, b)) = &*self.cache.lock().unwrap() {
            if *i == idx {
                return Ok(b.clone());
            }
        }
        let mut v = vec![0u8; self.block_size as usize];
        self.decode_block(idx, &mut v)?;
        let a = Arc::new(v);
        *self.cache.lock().unwrap() = Some((idx, a.clone()));
        Ok(a)
    }
}

impl ReadAt for PfscSource {
    fn read_at(&self, mut offset: u64, mut buf: &mut [u8]) -> io::Result<()> {
        if offset + buf.len() as u64 > self.data_len {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "lecture au-delà de la fin du PFSC"));
        }
        let bs = self.block_size;
        while !buf.is_empty() {
            let idx = offset / bs;
            let within = (offset % bs) as usize;
            let n = (bs as usize - within).min(buf.len());
            let (head, tail) = std::mem::take(&mut buf).split_at_mut(n);
            if within == 0 && n == bs as usize {
                self.decode_block(idx, head)?;
            } else {
                let blk = self.cached_block(idx)?;
                head.copy_from_slice(&blk[within..within + n]);
            }
            buf = tail;
            offset += n as u64;
        }
        Ok(())
    }
}
