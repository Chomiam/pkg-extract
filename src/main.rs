#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

slint::include_modules!();

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use pkgx::{Cancelled, Package, PkgKind, bytes::human_size, extract_package, scan};
use slint::{Image, Model, ModelRc, Rgba8Pixel, SharedPixelBuffer, VecModel};

type Packages = Arc<Mutex<Vec<Arc<Package>>>>;

/// Icône décodée hors du thread UI (les `slint::Image` ne sont pas `Send`).
struct Icon {
    w: u32,
    h: u32,
    rgba: Vec<u8>,
}

impl Icon {
    fn decode(png: &[u8]) -> Option<Icon> {
        let img = image::load_from_memory_with_format(png, image::ImageFormat::Png).ok()?;
        let small = img.resize(160, 160, image::imageops::FilterType::Triangle).to_rgba8();
        Some(Icon { w: small.width(), h: small.height(), rgba: small.into_raw() })
    }
    fn image(&self) -> Image {
        Image::from_rgba8(SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(&self.rgba, self.w, self.h))
    }
}

/// Un jeu et tous ses PKG (jeu de base, MAJ, DLC), indices dans la liste globale.
struct GroupData {
    title: String,
    title_id: String,
    icon: Option<Icon>,
    missing_base: bool,
    ids: Vec<usize>,
}

/// Regroupe les PKG par Title ID. `pkgs` doit être trié par `scan::sort_key`.
fn group_packages(pkgs: &[Arc<Package>]) -> Vec<GroupData> {
    let mut order: Vec<String> = Vec::new();
    let mut by_tid: HashMap<String, Vec<usize>> = HashMap::new();
    for (i, p) in pkgs.iter().enumerate() {
        let tid = p.title_id();
        by_tid.entry(tid.clone()).or_insert_with(|| {
            order.push(tid.clone());
            Vec::new()
        });
        by_tid.get_mut(&tid).unwrap().push(i);
    }
    let mut groups: Vec<GroupData> = order
        .into_iter()
        .map(|tid| {
            let ids = by_tid.remove(&tid).unwrap_or_default();
            let find = |k: PkgKind| ids.iter().map(|&i| &pkgs[i]).find(|p| p.kind() == k);
            let base = find(PkgKind::Game);
            // Le titre d'un DLC est celui du DLC : on préfère celui du jeu ou de sa MAJ.
            let reference = base.or(find(PkgKind::Update)).unwrap_or(&pkgs[ids[0]]);
            let icon = [base, find(PkgKind::Update)]
                .into_iter()
                .flatten()
                .chain(ids.iter().map(|&i| &pkgs[i]))
                .find_map(|p| p.icon_png.as_deref().and_then(Icon::decode));
            GroupData {
                title: reference.title(),
                title_id: tid,
                icon,
                missing_base: base.is_none(),
                ids,
            }
        })
        .collect();
    groups.sort_by_key(|g| g.title.to_lowercase());
    groups
}

fn item_kind(k: PkgKind) -> ItemKind {
    match k {
        PkgKind::Game => ItemKind::Game,
        PkgKind::Update => ItemKind::Update,
        PkgKind::Dlc => ItemKind::Dlc,
        PkgKind::Other => ItemKind::Other,
    }
}

fn file_name(p: &Package) -> String {
    p.path.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default()
}

fn make_item(id: usize, p: &Package) -> PkgItem {
    let (name, detail) = match p.kind() {
        PkgKind::Game => ("Jeu de base".to_string(), file_name(p)),
        PkgKind::Update if p.is_delta_patch() => ("Mise à jour (delta)".to_string(), file_name(p)),
        PkgKind::Update => ("Mise à jour".to_string(), file_name(p)),
        PkgKind::Dlc => (p.title(), format!("{}  ·  {}", p.content_label(), file_name(p))),
        PkgKind::Other => (p.title(), file_name(p)),
    };
    let status = if p.pfs_size == 0 {
        "Licence seule"
    } else if !p.can_extract() {
        "Non déchiffrable"
    } else if p.is_delta_patch() {
        "Prêt (delta)"
    } else {
        "Prêt"
    };
    PkgItem {
        id: id as i32,
        selected: p.can_extract(),
        extractable: p.can_extract(),
        kind: item_kind(p.kind()),
        name: name.into(),
        detail: detail.into(),
        version: p.version().into(),
        size: human_size(p.file_size).into(),
        status: status.into(),
        state: ItemState::Idle,
        progress: 0.0,
    }
}

fn make_group(g: &GroupData, pkgs: &[Arc<Package>]) -> GameGroup {
    let count = |k: PkgKind| g.ids.iter().filter(|&&i| pkgs[i].kind() == k).count();
    let mut parts = Vec::new();
    if count(PkgKind::Game) > 0 {
        parts.push("Jeu".to_string());
    }
    match count(PkgKind::Update) {
        0 => {}
        1 => parts.push("1 mise à jour".into()),
        n => parts.push(format!("{n} mises à jour")),
    }
    match count(PkgKind::Dlc) {
        0 => {}
        n => parts.push(format!("{n} DLC")),
    }
    let items: Vec<PkgItem> = g.ids.iter().map(|&i| make_item(i, &pkgs[i])).collect();
    let selectable = items.iter().filter(|i| i.extractable).count() as i32;
    let icon = g.icon.as_ref().map(Icon::image);
    GameGroup {
        title: g.title.clone().into(),
        title_id: g.title_id.clone().into(),
        summary: parts.join("  ·  ").into(),
        total_size: human_size(g.ids.iter().map(|&i| pkgs[i].file_size).sum()).into(),
        has_icon: icon.is_some(),
        icon: icon.unwrap_or_default(),
        missing_base: g.missing_base,
        selected: selectable,
        selectable,
        items: ModelRc::new(VecModel::from(items)),
    }
}

/// Applique `f` à chaque PKG affiché ; `f` renvoie `true` s'il a modifié l'élément.
/// Si `recount`, le compteur de sélection du groupe est recalculé.
fn update_items(ui: &AppWindow, recount: bool, mut f: impl FnMut(&mut PkgItem, usize) -> bool) {
    let groups = ui.get_groups();
    for gi in 0..groups.row_count() {
        let Some(mut g) = groups.row_data(gi) else { continue };
        let mut changed = false;
        for j in 0..g.items.row_count() {
            let Some(mut it) = g.items.row_data(j) else { continue };
            if f(&mut it, gi) {
                g.items.set_row_data(j, it);
                changed = true;
            }
        }
        if changed && recount {
            g.selected = g.items.iter().filter(|i| i.selected).count() as i32;
            groups.set_row_data(gi, g);
        }
    }
}

fn set_item_state(ui: &AppWindow, id: usize, state: ItemState, progress: f32) {
    update_items(ui, false, |it, _| {
        if it.id as usize != id {
            return false;
        }
        it.state = state;
        it.progress = progress;
        true
    });
}

fn refresh_selection(ui: &AppWindow, pkgs: &Packages) {
    let pkgs = pkgs.lock().unwrap();
    let (mut n, mut size) = (0, 0u64);
    for g in ui.get_groups().iter() {
        for it in g.items.iter().filter(|i| i.selected) {
            n += 1;
            size += pkgs.get(it.id as usize).map_or(0, |p| p.file_size);
        }
    }
    ui.set_selected_count(n);
    ui.set_selected_size(human_size(size).into());
}

/// Ajoute une ligne en tête du journal (le plus récent en haut).
fn log(ui: &AppWindow, line: &str) {
    let mut s = String::with_capacity(line.len() + 1 + ui.get_log_text().len());
    s.push_str(line);
    s.push('\n');
    s.push_str(&ui.get_log_text());
    s.truncate(s.floor_char_boundary(60_000));
    ui.set_log_text(s.into());
}

fn post_log(weak: &slint::Weak<AppWindow>, line: String) {
    let _ = weak.upgrade_in_event_loop(move |ui| log(&ui, &line));
}

fn pick_folder(title: &str, current: &str) -> Option<PathBuf> {
    let mut d = rfd::FileDialog::new().set_title(title);
    if !current.is_empty() && Path::new(current).is_dir() {
        d = d.set_directory(current);
    }
    d.pick_folder()
}

fn open_in_file_manager(path: &Path) {
    #[cfg(target_os = "linux")]
    let cmd = "xdg-open";
    #[cfg(target_os = "macos")]
    let cmd = "open";
    #[cfg(target_os = "windows")]
    let cmd = "explorer";
    let _ = std::process::Command::new(cmd).arg(path).spawn();
}

/// Mode développeur : `PKGX_SNAPSHOT=capture.png` enregistre une capture de la fenêtre
/// après l'analyse puis quitte. `PKGX_DEMO=1` simule des états d'extraction.
fn maybe_snapshot(ui: &AppWindow) {
    let Ok(path) = std::env::var("PKGX_SNAPSHOT") else { return };
    // Chemins neutres pour les captures publiées (README).
    if !ui.get_source_dir().is_empty() {
        ui.set_source_dir("~/PS4/dumps/Diablo III - CUSA00242".into());
        ui.set_output_dir("~/PS4/extracted".into());
    }
    if std::env::var("PKGX_DEMO").is_ok() {
        let mut k = 0;
        update_items(ui, false, |it, _| {
            k += 1;
            (it.state, it.progress) = match k {
                1 => (ItemState::Done, 1.0),
                2 => (ItemState::Running, 0.42),
                3 | 4 => (ItemState::Queued, 0.0),
                _ => return false,
            };
            true
        });
        ui.set_busy(true);
        ui.set_progress(0.37);
        ui.set_status_text("[2/8] Diablo III — Mise à jour v01.47 — 3,4 Go / 8,1 Go  ·  1,2 Go/s".into());
        ui.set_current_file("Update/CPKs/Patch2_6_0.cpk".into());
        ui.set_show_log(true);
        log(ui, "▶ [2/8] Mise à jour v01.47 → /extracted/CUSA00242-UPDATE");
        log(ui, "  ✓ 83 fichiers, 26,1 Go en 7,9 s");
    }
    let weak = ui.as_weak();
    slint::Timer::single_shot(Duration::from_millis(900), move || {
        let ui = weak.unwrap();
        match ui.window().take_snapshot() {
            Ok(buf) => {
                let img = image::RgbaImage::from_raw(buf.width(), buf.height(), buf.as_bytes().to_vec());
                match img.map(|i| i.save(&path)) {
                    Some(Ok(())) => eprintln!("capture enregistrée : {path}"),
                    other => eprintln!("échec de l'enregistrement de la capture : {other:?}"),
                }
            }
            Err(e) => eprintln!("take_snapshot : {e}"),
        }
        let _ = slint::quit_event_loop();
    });
}

fn main() -> Result<(), slint::PlatformError> {
    let ui = AppWindow::new()?;
    let packages: Packages = Arc::default();
    let cancel = Arc::new(AtomicBool::new(false));

    // Vérification de mise à jour au lancement (en arrière-plan, sans bloquer l'UI).
    ui.set_app_version(pkgx::update::CURRENT_VERSION.into());
    let release_url: Arc<Mutex<String>> = Arc::default();
    ui.on_open_update({
        let release_url = release_url.clone();
        move || {
            let url = release_url.lock().unwrap().clone();
            if !url.is_empty() {
                open_in_file_manager(Path::new(&url));
            }
        }
    });
    if let Ok(fake) = std::env::var("PKGX_FAKE_UPDATE") {
        ui.set_update_version(fake.into()); // pour les captures d'écran
    } else {
        let weak = ui.as_weak();
        let release_url = release_url.clone();
        std::thread::spawn(move || match pkgx::update::check() {
            Ok(Some(rel)) => {
                *release_url.lock().unwrap() = rel.url.clone();
                let _ = weak.upgrade_in_event_loop(move |ui| {
                    log(&ui, &format!("Nouvelle version disponible : {} — {}", rel.tag, rel.url));
                    ui.set_update_version(rel.tag.into());
                });
            }
            Ok(None) => {}
            Err(e) => post_log(&weak, format!("Vérification des mises à jour impossible : {e:#}")),
        });
    }

    match std::env::var("PKGX_THEME").as_deref() {
        Ok("dark") => ui.invoke_set_dark(true),
        Ok("light") => ui.invoke_set_dark(false),
        _ => {}
    }
    if let Some((w, h)) = std::env::var("PKGX_SIZE").ok().and_then(|s| {
        let (w, h) = s.split_once('x')?;
        Some((w.parse().ok()?, h.parse().ok()?))
    }) {
        ui.window().set_size(slint::LogicalSize::new(w, h));
    }

    ui.on_browse_source({
        let weak = ui.as_weak();
        move || {
            let ui = weak.unwrap();
            if let Some(p) = pick_folder("Dossier des dumps PS4", &ui.get_source_dir()) {
                ui.set_source_dir(p.display().to_string().into());
                ui.set_output_dir(p.join("extracted").display().to_string().into());
                ui.invoke_scan();
            }
        }
    });

    ui.on_browse_output({
        let weak = ui.as_weak();
        move || {
            let ui = weak.unwrap();
            if let Some(p) = pick_folder("Dossier de sortie", &ui.get_output_dir()) {
                ui.set_output_dir(p.display().to_string().into());
            }
        }
    });

    ui.on_open_output({
        let weak = ui.as_weak();
        move || {
            let ui = weak.unwrap();
            let out = PathBuf::from(ui.get_output_dir().as_str());
            if out.is_dir() {
                open_in_file_manager(&out);
            } else {
                ui.set_show_log(true);
                log(&ui, "Le dossier de sortie n'existe pas encore.");
            }
        }
    });

    ui.on_scan({
        let weak = ui.as_weak();
        let packages = packages.clone();
        move || {
            let ui = weak.unwrap();
            let dir = PathBuf::from(ui.get_source_dir().trim());
            if !dir.is_dir() {
                ui.set_show_log(true);
                log(&ui, &format!("✗ Dossier introuvable : {}", dir.display()));
                return;
            }
            if ui.get_output_dir().is_empty() {
                ui.set_output_dir(dir.join("extracted").display().to_string().into());
            }
            ui.set_busy(true);
            ui.set_scanning(true);
            ui.set_groups(ModelRc::default());
            ui.set_selected_count(0);
            ui.set_progress(0.0);
            ui.set_status_text(format!("Analyse de {}…", dir.display()).into());
            let weak = weak.clone();
            let packages = packages.clone();
            std::thread::spawn(move || {
                let started = Instant::now();
                let files = scan::find_pkg_files(&dir);
                let mut errors = Vec::new();
                let mut pkgs: Vec<Arc<Package>> = Vec::new();
                for (path, r) in scan::open_all(&files) {
                    match r {
                        Ok(p) => pkgs.push(Arc::new(p)),
                        Err(e) => errors.push(format!(
                            "✗ {} : {e:#}",
                            path.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default()
                        )),
                    }
                }
                scan::sort_packages(&mut pkgs);
                let groups = group_packages(&pkgs);
                let count = |k: PkgKind| pkgs.iter().filter(|p| p.kind() == k).count() as i32;
                let counts = (count(PkgKind::Game), count(PkgKind::Update), count(PkgKind::Dlc));
                *packages.lock().unwrap() = pkgs.clone();
                let elapsed = started.elapsed();
                let packages = packages.clone();
                let _ = weak.upgrade_in_event_loop(move |ui| {
                    let rows: Vec<GameGroup> = groups.iter().map(|g| make_group(g, &pkgs)).collect();
                    ui.set_groups(ModelRc::new(VecModel::from(rows)));
                    ui.set_game_count(counts.0);
                    ui.set_update_count(counts.1);
                    ui.set_dlc_count(counts.2);
                    for e in &errors {
                        log(&ui, e);
                    }
                    if !errors.is_empty() {
                        ui.set_show_log(true);
                    }
                    log(
                        &ui,
                        &format!(
                            "Analyse : {} PKG dans {} titre(s), {} erreur(s), {:.1} s",
                            pkgs.len(),
                            groups.len(),
                            errors.len(),
                            elapsed.as_secs_f64()
                        ),
                    );
                    ui.set_status_text(
                        format!("{} PKG trouvés, regroupés en {} titre(s).", pkgs.len(), groups.len()).into(),
                    );
                    ui.set_busy(false);
                    ui.set_scanning(false);
                    refresh_selection(&ui, &packages);
                    maybe_snapshot(&ui);
                });
            });
        }
    });

    ui.on_toggle_item({
        let weak = ui.as_weak();
        let packages = packages.clone();
        move |id, checked| {
            let ui = weak.unwrap();
            update_items(&ui, true, |it, _| {
                if it.id != id || !it.extractable {
                    return false;
                }
                it.selected = checked;
                true
            });
            refresh_selection(&ui, &packages);
        }
    });

    ui.on_toggle_group({
        let weak = ui.as_weak();
        let packages = packages.clone();
        move |group, checked| {
            let ui = weak.unwrap();
            update_items(&ui, true, |it, gi| {
                if gi != group as usize || !it.extractable || it.selected == checked {
                    return false;
                }
                it.selected = checked;
                true
            });
            refresh_selection(&ui, &packages);
        }
    });

    ui.on_select_all({
        let weak = ui.as_weak();
        let packages = packages.clone();
        move |all| {
            let ui = weak.unwrap();
            update_items(&ui, true, |it, _| {
                let want = all && it.extractable;
                if it.selected == want {
                    return false;
                }
                it.selected = want;
                true
            });
            refresh_selection(&ui, &packages);
        }
    });

    ui.on_cancel({
        let weak = ui.as_weak();
        let cancel = cancel.clone();
        move || {
            cancel.store(true, Ordering::Relaxed);
            weak.unwrap().set_status_text("Annulation…".into());
        }
    });

    ui.on_extract({
        let weak = ui.as_weak();
        let packages = packages.clone();
        let cancel = cancel.clone();
        move || {
            let ui = weak.unwrap();
            let out = PathBuf::from(ui.get_output_dir().trim());
            if out.as_os_str().is_empty() {
                ui.set_show_log(true);
                log(&ui, "✗ Choisis d'abord un dossier de sortie.");
                return;
            }
            let all = packages.lock().unwrap().clone();
            let mut ids: Vec<usize> = Vec::new();
            update_items(&ui, false, |it, _| {
                let sel = it.selected;
                if sel {
                    ids.push(it.id as usize);
                }
                it.state = if sel { ItemState::Queued } else { ItemState::Idle };
                it.progress = 0.0;
                true
            });
            // Ordre : jeu, MAJ (version croissante), DLC — la fusion écrase donc correctement.
            ids.sort_by_cached_key(|&i| scan::sort_key(&all[i]));
            let jobs: Vec<(usize, Arc<Package>)> =
                ids.into_iter().filter_map(|i| all.get(i).map(|p| (i, p.clone()))).collect();
            if jobs.is_empty() {
                return;
            }
            let merge = ui.get_merge_updates();
            cancel.store(false, Ordering::Relaxed);
            ui.set_busy(true);
            ui.set_progress(0.0);

            let weak = weak.clone();
            let cancel = cancel.clone();
            std::thread::spawn(move || {
                let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).min(8);
                let weight = |p: &Package| p.pfs_size.max(1);
                let total_weight: u64 = jobs.iter().map(|(_, p)| weight(p)).sum();
                let n = jobs.len();
                let started = Instant::now();
                let (mut acc_weight, mut acc_bytes) = (0u64, 0u64);
                let (mut ok, mut failed, mut cancelled) = (0, 0, false);

                for (k, (id, p)) in jobs.iter().enumerate() {
                    let id = *id;
                    let dest = scan::dest_for(p, &out, merge);
                    let name = match p.kind() {
                        PkgKind::Dlc => format!("{} ({})", p.title(), p.content_label()),
                        kind => format!("{} — {} v{}", p.title(), kind.label(), p.version()),
                    };
                    post_log(&weak, format!("▶ [{}/{n}] {name} → {}", k + 1, dest.display()));
                    let _ = weak.upgrade_in_event_loop(move |ui| set_item_state(&ui, id, ItemState::Running, 0.0));
                    let w = weight(p);
                    let last = Mutex::new(Instant::now() - Duration::from_secs(1));
                    let job_start = Instant::now();
                    let res = extract_package(p, &dest, threads, &cancel, &|done, total, file| {
                        {
                            let mut l = last.lock().unwrap();
                            if l.elapsed() < Duration::from_millis(100) && done != total {
                                return;
                            }
                            *l = Instant::now();
                        }
                        let frac = if total > 0 { done as f64 / total as f64 } else { 1.0 };
                        let overall = ((acc_weight as f64 + frac * w as f64) / total_weight as f64) as f32;
                        let speed = (acc_bytes + done) as f64 / started.elapsed().as_secs_f64().max(0.001);
                        let status = format!(
                            "[{}/{n}] {name} — {} / {}  ·  {}/s",
                            k + 1,
                            human_size(done),
                            human_size(total),
                            human_size(speed as u64)
                        );
                        let file = file.to_string();
                        let _ = weak.upgrade_in_event_loop(move |ui| {
                            ui.set_progress(overall);
                            ui.set_status_text(status.into());
                            ui.set_current_file(file.into());
                            set_item_state(&ui, id, ItemState::Running, frac as f32);
                        });
                    });
                    acc_weight += w;
                    let final_state = match res {
                        Ok(s) => {
                            ok += 1;
                            acc_bytes += s.bytes;
                            post_log(
                                &weak,
                                format!(
                                    "  ✓ {} fichiers, {} en {:.1} s",
                                    s.files,
                                    human_size(s.bytes),
                                    job_start.elapsed().as_secs_f64()
                                ),
                            );
                            for warn in s.warnings.iter().take(20) {
                                post_log(&weak, format!("  ⚠ {warn}"));
                            }
                            ItemState::Done
                        }
                        Err(e) if e.downcast_ref::<Cancelled>().is_some() => {
                            cancelled = true;
                            post_log(&weak, "  ■ Annulé (fichiers partiels conservés)".into());
                            ItemState::Cancelled
                        }
                        Err(e) => {
                            failed += 1;
                            post_log(&weak, format!("  ✗ {e:#}"));
                            ItemState::Failed
                        }
                    };
                    let _ = weak.upgrade_in_event_loop(move |ui| set_item_state(&ui, id, final_state, 1.0));
                    if cancelled {
                        break;
                    }
                }

                let summary = if cancelled {
                    format!("Annulé — {ok} PKG extrait(s).")
                } else {
                    format!(
                        "Terminé : {ok} réussi(s), {failed} échec(s) — {} en {:.0} s",
                        human_size(acc_bytes),
                        started.elapsed().as_secs_f64()
                    )
                };
                let _ = weak.upgrade_in_event_loop(move |ui| {
                    // Les PKG restés « en attente » (annulation) reviennent à l'état normal.
                    update_items(&ui, false, |it, _| {
                        if it.state != ItemState::Queued {
                            return false;
                        }
                        it.state = ItemState::Idle;
                        true
                    });
                    if !cancelled {
                        ui.set_progress(1.0);
                    }
                    if failed > 0 {
                        ui.set_show_log(true);
                    }
                    ui.set_busy(false);
                    ui.set_current_file("".into());
                    ui.set_status_text(summary.clone().into());
                    log(&ui, &summary);
                });
            });
        }
    });

    // `pkg-extract <dossier>` : analyse directe au démarrage.
    if let Some(dir) = std::env::args().nth(1) {
        ui.set_source_dir(dir.into());
        ui.invoke_scan();
    } else {
        maybe_snapshot(&ui);
    }

    ui.run()
}
