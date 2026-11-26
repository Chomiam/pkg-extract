//! Détection des PKG dans un dossier et organisation de la sortie.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::Result;
use rayon::prelude::*;
use walkdir::WalkDir;

use crate::bytes::safe_component;
use crate::package::{Package, PkgKind};

/// Tous les fichiers .pkg (récursif, liens suivis), triés par chemin.
pub fn find_pkg_files(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = WalkDir::new(dir)
        .follow_links(true)
        .max_depth(12)
        .into_iter()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_file())
        .filter(|e| e.path().extension().is_some_and(|x| x.eq_ignore_ascii_case("pkg")))
        .map(|e| e.into_path())
        .collect();
    v.sort();
    v
}

/// Ouvre les PKG en parallèle.
pub fn open_all(paths: &[PathBuf]) -> Vec<(PathBuf, Result<Package>)> {
    paths.par_iter().map(|p| (p.clone(), Package::open(p))).collect()
}

fn kind_order(k: PkgKind) -> u8 {
    match k {
        PkgKind::Game => 0,
        PkgKind::Update => 1,
        PkgKind::Dlc => 2,
        PkgKind::Other => 3,
    }
}

/// Clé de tri : par jeu, puis jeu → mises à jour (version croissante) → DLC.
pub fn sort_key(p: &Package) -> (String, u8, u32, String) {
    (p.title_id(), kind_order(p.kind()), p.version_key(), p.content_id.clone())
}

pub fn sort_packages(v: &mut [Arc<Package>]) {
    v.sort_by_cached_key(|p| sort_key(p));
}

/// Dossier de destination d'un PKG.
///
/// * Jeu → `<sortie>/CUSA00242`
/// * Mise à jour → `<sortie>/CUSA00242-UPDATE` (ou dans le dossier du jeu si `merge_updates`)
/// * DLC → `<sortie>/CUSA00242-DLC/<label>`
pub fn dest_for(p: &Package, out_root: &Path, merge_updates: bool) -> PathBuf {
    let tid = safe_component(&p.title_id());
    match p.kind() {
        PkgKind::Game => out_root.join(&tid),
        PkgKind::Update if merge_updates => out_root.join(&tid),
        PkgKind::Update => out_root.join(format!("{tid}-UPDATE")),
        PkgKind::Dlc => out_root.join(format!("{tid}-DLC")).join(safe_component(&p.content_label())),
        PkgKind::Other => out_root.join(safe_component(&p.content_id)),
    }
}
