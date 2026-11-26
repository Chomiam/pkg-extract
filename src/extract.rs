//! Extraction d'un PKG vers un dossier.

use std::{
    fs::{self, File},
    io::Write,
    path::Path,
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
};

use anyhow::{Context, Result};
use rayon::prelude::*;

use crate::package::Package;

/// Erreur renvoyée quand l'utilisateur annule.
#[derive(Debug)]
pub struct Cancelled;

impl std::fmt::Display for Cancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("extraction annulée")
    }
}
impl std::error::Error for Cancelled {}

#[derive(Debug, Default)]
pub struct ExtractStats {
    pub files: u64,
    pub bytes: u64,
    pub warnings: Vec<String>,
}

/// Rappel de progression : (octets faits, octets total, fichier courant).
pub type ProgressFn<'a> = &'a (dyn Fn(u64, u64, &str) + Sync);

const CHUNK: u64 = 4 << 20; // multiple de 64 Kio : lectures PFSC alignées

/// Extrait `pkg` dans `dest` : sce_sys/ (entrées du PKG) puis tout le contenu PFS.
pub fn extract_package(
    pkg: &Package,
    dest: &Path,
    threads: usize,
    cancel: &AtomicBool,
    progress: ProgressFn<'_>,
) -> Result<ExtractStats> {
    let mut stats = ExtractStats::default();
    fs::create_dir_all(dest).with_context(|| format!("création de {}", dest.display()))?;

    // 1. Entrées de la table PKG → sce_sys/
    let sce = dest.join("sce_sys");
    for e in &pkg.entries {
        let Some(name) = pkg.sce_sys_name(e) else { continue };
        match pkg.read_entry(e) {
            Ok((data, still_encrypted)) => {
                // license.info (0x401) est toujours chiffré avec la clé 2, inconnue et inutile ici.
                if still_encrypted && e.id != 0x0401 {
                    stats.warnings.push(format!("sce_sys/{name} : laissé chiffré (clé {})", e.key_index()));
                }
                let p = sce.join(&name);
                if let Some(parent) = p.parent() {
                    fs::create_dir_all(parent)?;
                }
                fs::write(&p, &data).with_context(|| format!("écriture de {}", p.display()))?;
                stats.files += 1;
                stats.bytes += data.len() as u64;
            }
            Err(err) => stats.warnings.push(format!("sce_sys/{name} : {err:#}")),
        }
    }

    if pkg.pfs_size == 0 {
        return Ok(stats);
    }

    // 2. Contenu du PFS interne
    let image = pkg.open_image()?;
    for s in &image.tree.skipped {
        stats.warnings.push(format!("ignoré (chemin non sûr) : {s}"));
    }
    for d in &image.tree.dirs {
        fs::create_dir_all(dest.join(d))?;
    }
    let total: u64 = image.tree.files.iter().map(|f| f.size).sum();
    let done = AtomicU64::new(0);
    progress(0, total, "");

    let pool = rayon::ThreadPoolBuilder::new().num_threads(threads.max(1)).build()?;
    pool.install(|| {
        image.tree.files.par_iter().try_for_each(|f| -> Result<()> {
            if cancel.load(Ordering::Relaxed) {
                return Err(Cancelled.into());
            }
            let (src, len) = image.pfs.open_file(f.ino).with_context(|| format!("ouverture de {}", f.path))?;
            let out_path = dest.join(&f.path);
            let mut out =
                File::create(&out_path).with_context(|| format!("création de {}", out_path.display()))?;
            let mut buf = vec![0u8; CHUNK.min(len) as usize];
            let mut off = 0u64;
            while off < len {
                if cancel.load(Ordering::Relaxed) {
                    return Err(Cancelled.into());
                }
                let n = CHUNK.min(len - off) as usize;
                src.read_at(off, &mut buf[..n]).with_context(|| format!("lecture de {}", f.path))?;
                out.write_all(&buf[..n]).with_context(|| format!("écriture de {}", out_path.display()))?;
                off += n as u64;
                let d = done.fetch_add(n as u64, Ordering::Relaxed) + n as u64;
                progress(d, total, &f.path);
            }
            Ok(())
        })
    })?;

    stats.files += image.tree.files.len() as u64;
    stats.bytes += done.load(Ordering::Relaxed);
    progress(total, total, "");
    Ok(stats)
}
