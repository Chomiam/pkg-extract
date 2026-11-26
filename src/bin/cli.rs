//! Outil en ligne de commande : `pkg-extract-cli scan|info|list|extract …`

use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::AtomicBool,
    },
    time::{Duration, Instant},
};

use anyhow::{Result, bail};
use pkgx::{Package, bytes::human_size, extract_package, scan};

const USAGE: &str = "\
Usage :
  pkg-extract-cli scan <dossier>              liste les PKG reconnus
  pkg-extract-cli info <fichier.pkg>          détails d'un PKG
  pkg-extract-cli list <fichier.pkg>          arborescence du contenu
  pkg-extract-cli extract <fichier.pkg|dossier> <sortie> [--merge]
";

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let arg = |i: usize| args.get(i).map(PathBuf::from);
    match (args.first().map(String::as_str), arg(1), arg(2)) {
        (Some("scan"), Some(dir), _) => cmd_scan(&dir),
        (Some("info"), Some(f), _) => cmd_info(&f),
        (Some("list"), Some(f), _) => cmd_list(&f),
        (Some("extract"), Some(src), Some(out)) => cmd_extract(&src, &out, args.iter().any(|a| a == "--merge")),
        _ => {
            eprint!("{USAGE}");
            std::process::exit(2);
        }
    }
}

fn cmd_scan(dir: &Path) -> Result<()> {
    let files = scan::find_pkg_files(dir);
    println!("{} fichier(s) .pkg trouvé(s)", files.len());
    for (path, r) in scan::open_all(&files) {
        match r {
            Ok(p) => println!(
                "{:<11} {:<10} v{:<6} {:>9}  {:<40} {}  [{}]",
                p.kind().label(),
                p.title_id(),
                p.version(),
                human_size(p.file_size),
                p.content_id,
                p.title(),
                p.status_text()
            ),
            Err(e) => println!("ERREUR     {} : {e:#}", path.display()),
        }
    }
    Ok(())
}

fn cmd_info(f: &Path) -> Result<()> {
    let p = Package::open(f)?;
    println!("Fichier       : {}", p.path.display());
    println!("Taille        : {}", human_size(p.file_size));
    println!("Titre         : {}", p.title());
    println!("Type          : {} (catégorie {:?})", p.kind().label(), p.category());
    println!("Content ID    : {}", p.content_id);
    println!("Version       : {}", p.version());
    println!("content_type  : {:#x}  content_flags : {:#010x}  drm : {:#x}", p.content_type, p.content_flags, p.drm_type);
    println!("PFS           : offset {:#x}, taille {}, flags {:#018x}, chiffré {:?}", p.pfs_offset, human_size(p.pfs_size), p.pfs_flags, p.pfs_encrypted);
    println!("fake PKG      : {}", p.is_fake());
    println!("Statut        : {}", p.status_text());
    println!("Entrées ({}) :", p.entries.len());
    for e in &p.entries {
        println!(
            "  {:#06x}  {:>9}  {}{}",
            e.id,
            e.size,
            p.sce_sys_name(e).unwrap_or_else(|| "(interne)".into()),
            if e.encrypted() { format!("  [chiffré, clé {}]", e.key_index()) } else { String::new() }
        );
    }
    if let Some(sfo) = &p.sfo {
        println!("param.sfo :");
        for (k, v) in &sfo.entries {
            println!("  {k:<20} {v:?}");
        }
    }
    Ok(())
}

fn cmd_list(f: &Path) -> Result<()> {
    let p = Package::open(f)?;
    let img = p.open_image()?;
    for d in &img.tree.dirs {
        println!("{d}/");
    }
    for file in &img.tree.files {
        println!("{:>12}  {}", file.size, file.path);
    }
    let total: u64 = img.tree.files.iter().map(|f| f.size).sum();
    println!("{} dossiers, {} fichiers, {}", img.tree.dirs.len(), img.tree.files.len(), human_size(total));
    Ok(())
}

fn cmd_extract(src: &Path, out: &Path, merge: bool) -> Result<()> {
    let files = if src.is_dir() { scan::find_pkg_files(src) } else { vec![src.to_path_buf()] };
    let mut pkgs = Vec::new();
    for (path, r) in scan::open_all(&files) {
        match r {
            Ok(p) => pkgs.push(Arc::new(p)),
            Err(e) => eprintln!("ignoré {} : {e:#}", path.display()),
        }
    }
    if pkgs.is_empty() {
        bail!("aucun PKG à extraire");
    }
    scan::sort_packages(&mut pkgs);
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).min(8);
    let cancel = AtomicBool::new(false);
    let mut failures = 0;
    for p in &pkgs {
        let dest = scan::dest_for(p, out, merge);
        eprintln!("▶ {} [{}] → {}", p.title(), p.content_id, dest.display());
        let start = Instant::now();
        let last = Mutex::new(Instant::now());
        let res = extract_package(p, &dest, threads, &cancel, &|done, total, _file| {
            let mut l = last.lock().unwrap();
            if l.elapsed() >= Duration::from_millis(500) || done == total {
                *l = Instant::now();
                let speed = done as f64 / start.elapsed().as_secs_f64().max(0.001);
                eprint!("\r  {} / {}  ({}/s)        ", human_size(done), human_size(total), human_size(speed as u64));
            }
        });
        eprintln!();
        match res {
            Ok(s) => {
                eprintln!("  ✓ {} fichiers, {} en {:.1} s", s.files, human_size(s.bytes), start.elapsed().as_secs_f64());
                for w in s.warnings {
                    eprintln!("  ⚠ {w}");
                }
            }
            Err(e) => {
                failures += 1;
                eprintln!("  ✗ {e:#}");
            }
        }
    }
    if failures > 0 {
        bail!("{failures} PKG en échec");
    }
    Ok(())
}
