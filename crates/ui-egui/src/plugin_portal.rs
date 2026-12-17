//! Built-in Open-Source Plugin Portal (SWTDR34MZ / P0RT4L integration).
//!
//! Fetches the live plugin catalog from `https://swtdr34mz-afk.github.io/releases.json`
//! (with a built-in offline catalog fallback), lets the user search and filter free VST3/CLAP
//! synths, drum machines, and FX, and provides one-click Install, Update, and Remove directly
//! into the user's standard VST3/CLAP folder with automatic VST3 rescanning and no admin rights.

use crate::SoundApp;
use crate::theme::Tokens;
use egui::{Color32, RichText, Ui};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};

pub const PORTAL_HOME_URL: &str = "https://swtdr34mz-afk.github.io/#p0rt4l";
const RELEASES_JSON_URL: &str = "https://swtdr34mz-afk.github.io/releases.json";
const MAX_DOWNLOAD_BYTES: u64 = 300 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PortalCategory {
    Synth,
    Drum,
    Fx,
}

impl PortalCategory {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Synth => "Synth",
            Self::Drum => "Drum",
            Self::Fx => "FX",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PortalFilter {
    #[default]
    All,
    Synth,
    Drum,
    Fx,
    Installed,
    Updates,
}

impl PortalFilter {
    const ALL: [Self; 6] = [Self::All, Self::Synth, Self::Drum, Self::Fx, Self::Installed, Self::Updates];

    const fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Synth => "Synths",
            Self::Drum => "Drums",
            Self::Fx => "FX",
            Self::Installed => "Installed",
            Self::Updates => "Updates",
        }
    }
}

/// One installable plugin entry shown in the Plugin Portal.
#[derive(Debug, Clone)]
pub struct PortalPlugin {
    pub repo: String,
    pub name: String,
    pub category: PortalCategory,
    pub summary: String,
    pub latest_version: String,
    pub download_url: String,
    pub release_date: String,
    pub repo_url: String,
}

/// On-disk record for a plugin installed by the Plugin Portal.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstalledRecord {
    pub version: String,
    pub bundles: Vec<String>,
    pub installed_at: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct PortalManifest {
    installed: BTreeMap<String, InstalledRecord>,
}

enum PortalJobMsg {
    CatalogRefreshed(Result<Vec<PortalPlugin>, String>),
    InstallFinished { repo: String, name: String, result: Result<InstalledRecord, String> },
    RemoveFinished { repo: String, name: String, result: Result<(), String> },
}

/// Persistent UI state for the built-in Open-Source Plugin Portal.
pub struct PluginPortalState {
    pub catalog: Vec<PortalPlugin>,
    pub installed: BTreeMap<String, InstalledRecord>,
    pub query: String,
    pub filter: PortalFilter,
    pub status: String,
    pub busy_repo: Option<String>,
    pub refreshing: bool,
    pub catalog_synced: bool,
    rx: Option<Receiver<PortalJobMsg>>,
    pending_batch: Vec<String>,
}

impl Default for PluginPortalState {
    fn default() -> Self {
        let mut s = Self {
            catalog: builtin_catalog(),
            installed: BTreeMap::new(),
            query: String::new(),
            filter: PortalFilter::All,
            status: String::new(),
            busy_repo: None,
            refreshing: false,
            catalog_synced: false,
            rx: None,
            pending_batch: Vec::new(),
        };
        s.reload_installed();
        s
    }
}

impl PluginPortalState {
    pub fn reload_installed(&mut self) {
        let root = portal_vst3_dir();
        let mut manifest = load_manifest(&root);
        // Reconcile disk folders: keep records whose folder still exists, and detect untracked folders.
        manifest.installed.retain(|repo, _| root.join(repo).is_dir());
        if let Ok(entries) = std::fs::read_dir(&root) {
            for entry in entries.flatten() {
                let p = entry.path();
                if !p.is_dir() {
                    continue;
                }
                let Some(repo) = p.file_name().and_then(|n| n.to_str()).map(str::to_string) else {
                    continue;
                };
                if repo.starts_with('.') || manifest.installed.contains_key(&repo) {
                    continue;
                }
                let bundles = find_bundles_in_dir(&p);
                if !bundles.is_empty() {
                    manifest.installed.insert(repo, InstalledRecord { version: "local".into(), bundles, installed_at: String::new() });
                }
            }
        }
        self.installed = manifest.installed;
    }

    pub fn has_update(&self, p: &PortalPlugin) -> bool {
        let Some(rec) = self.installed.get(&p.repo) else {
            return false;
        };
        !p.latest_version.is_empty() && rec.version != p.latest_version && rec.version != "local"
    }

    pub fn updates_count(&self) -> usize {
        self.catalog.iter().filter(|p| self.has_update(p)).count()
    }
}

/// Standard per-user VST3 portal install folder (no admin rights required, scanned automatically).
pub fn portal_vst3_dir() -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            return PathBuf::from(local).join("Programs").join("Common").join("VST3").join("SoundCraft-Portal");
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home).join("Library").join("Audio").join("Plug-Ins").join("VST3").join("SoundCraft-Portal");
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home).join(".vst3").join("SoundCraft-Portal");
        }
    }
    std::env::temp_dir().join("SoundCraft-Portal").join("VST3")
}

/// Standard per-user CLAP portal install folder for archives that also ship `.clap` bundles.
pub fn portal_clap_dir() -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            return PathBuf::from(local).join("Programs").join("Common").join("CLAP").join("SoundCraft-Portal");
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home).join("Library").join("Audio").join("Plug-Ins").join("CLAP").join("SoundCraft-Portal");
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home).join(".clap").join("SoundCraft-Portal");
        }
    }
    std::env::temp_dir().join("SoundCraft-Portal").join("CLAP")
}

fn manifest_path(root: &Path) -> PathBuf {
    root.join("installed.json")
}

fn load_manifest(root: &Path) -> PortalManifest {
    std::fs::read_to_string(manifest_path(root)).ok().and_then(|s| serde_json::from_str::<PortalManifest>(&s).ok()).unwrap_or_default()
}

fn save_manifest(root: &Path, installed: &BTreeMap<String, InstalledRecord>) -> Result<(), String> {
    std::fs::create_dir_all(root).map_err(|e| format!("create portal dir: {e}"))?;
    let m = PortalManifest { installed: installed.clone() };
    let text = serde_json::to_string_pretty(&m).map_err(|e| format!("serialize manifest: {e}"))?;
    std::fs::write(manifest_path(root), text).map_err(|e| format!("write manifest: {e}"))
}

fn find_bundles_in_dir(dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return out;
    };
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.ends_with(".vst3") || name.ends_with(".clap") {
            out.push(name);
        }
    }
    out.sort();
    out
}

/// Polls background portal jobs once per UI frame.
pub(crate) fn step(app: &mut SoundApp, ctx: &egui::Context) {
    let Some(rx) = &app.studio_tools.portal.rx else {
        return;
    };
    match rx.try_recv() {
        Ok(msg) => {
            app.studio_tools.portal.rx = None;
            handle_job_msg(app, msg);
            if app.studio_tools.portal.busy_repo.is_none()
                && let Some(next_repo) = app.studio_tools.portal.pending_batch.pop()
            {
                start_install_repo(app, &next_repo);
            }
            ctx.request_repaint();
        }
        Err(std::sync::mpsc::TryRecvError::Empty) => {
            ctx.request_repaint_after(std::time::Duration::from_millis(120));
        }
        Err(std::sync::mpsc::TryRecvError::Disconnected) => {
            app.studio_tools.portal.rx = None;
            app.studio_tools.portal.refreshing = false;
            app.studio_tools.portal.busy_repo = None;
        }
    }
}

fn handle_job_msg(app: &mut SoundApp, msg: PortalJobMsg) {
    match msg {
        PortalJobMsg::CatalogRefreshed(Ok(items)) => {
            let n = items.len();
            app.studio_tools.portal.catalog = items;
            app.studio_tools.portal.refreshing = false;
            app.studio_tools.portal.catalog_synced = true;
            app.studio_tools.portal.reload_installed();
            let updates = app.studio_tools.portal.updates_count();
            app.studio_tools.portal.status = if updates > 0 {
                format!("Synced {n} plugins from SWTDR34MZ ({updates} update(s) available).")
            } else {
                format!("Synced {n} plugins from SWTDR34MZ.")
            };
        }
        PortalJobMsg::CatalogRefreshed(Err(e)) => {
            app.studio_tools.portal.refreshing = false;
            app.studio_tools.portal.status = format!("Catalog sync failed (using built-in list): {e}");
        }
        PortalJobMsg::InstallFinished { repo, name, result } => {
            app.studio_tools.portal.busy_repo = None;
            match result {
                Ok(rec) => {
                    let ver = rec.version.clone();
                    let count = rec.bundles.len();
                    app.studio_tools.portal.installed.insert(repo, rec);
                    let _ = save_manifest(&portal_vst3_dir(), &app.studio_tools.portal.installed);
                    trigger_plugin_rescan(app);
                    let msg = format!("Installed {name} ({ver}, {count} bundle(s)) and rescanned VST3 plugins.");
                    app.studio_tools.portal.status = msg.clone();
                    app.ui.status = msg;
                }
                Err(e) => {
                    let msg = format!("Install `{name}` failed: {e}");
                    app.studio_tools.portal.status = msg.clone();
                    app.ui.status = msg;
                }
            }
        }
        PortalJobMsg::RemoveFinished { repo, name, result } => {
            app.studio_tools.portal.busy_repo = None;
            match result {
                Ok(()) => {
                    app.studio_tools.portal.installed.remove(&repo);
                    let _ = save_manifest(&portal_vst3_dir(), &app.studio_tools.portal.installed);
                    trigger_plugin_rescan(app);
                    let msg = format!("Removed {name} and rescanned VST3 plugins.");
                    app.studio_tools.portal.status = msg.clone();
                    app.ui.status = msg;
                }
                Err(e) => {
                    let msg = format!("Remove `{name}` failed: {e}");
                    app.studio_tools.portal.status = msg.clone();
                    app.ui.status = msg;
                }
            }
        }
    }
}

fn trigger_plugin_rescan(app: &mut SoundApp) {
    let portal_dir = portal_vst3_dir();
    let dir_str = portal_dir.to_string_lossy().into_owned();
    if portal_dir.is_dir() && !app.ui.vst3_paths.iter().any(|p| p.eq_ignore_ascii_case(&dir_str)) {
        app.ui.vst3_paths.push(dir_str);
    }
    soundcraft_vst3_host::set_extra_search_dirs(app.ui.vst3_paths.iter().map(PathBuf::from).collect());
    let _ = soundcraft_vst3_host::rescan_in_background();
}

/// Starts a background refresh of the live SWTDR34MZ release catalog.
pub(crate) fn start_refresh(app: &mut SoundApp) {
    if app.studio_tools.portal.rx.is_some() {
        return;
    }
    app.studio_tools.portal.refreshing = true;
    app.studio_tools.portal.status = "Fetching latest SWTDR34MZ plugin releases...".into();
    let (tx, rx) = channel();
    app.studio_tools.portal.rx = Some(rx);
    #[cfg(not(target_arch = "wasm32"))]
    std::thread::spawn(move || {
        let res = fetch_live_catalog();
        let _ = tx.send(PortalJobMsg::CatalogRefreshed(res));
    });
    #[cfg(target_arch = "wasm32")]
    {
        let _ = tx.send(PortalJobMsg::CatalogRefreshed(Err("not available in browser builds".into())));
    }
}

pub(crate) fn start_install_repo(app: &mut SoundApp, repo: &str) {
    if app.studio_tools.portal.rx.is_some() {
        return;
    }
    let Some(plugin) = app.studio_tools.portal.catalog.iter().find(|p| p.repo == repo).cloned() else {
        return;
    };
    app.studio_tools.portal.busy_repo = Some(plugin.repo.clone());
    app.studio_tools.portal.status = format!("Downloading & installing {} ({})...", plugin.name, plugin.latest_version);
    let (tx, rx) = channel();
    app.studio_tools.portal.rx = Some(rx);
    #[cfg(not(target_arch = "wasm32"))]
    std::thread::spawn(move || {
        let res = install_plugin_blocking(&plugin, &portal_vst3_dir(), &portal_clap_dir());
        let _ = tx.send(PortalJobMsg::InstallFinished { repo: plugin.repo, name: plugin.name, result: res });
    });
    #[cfg(target_arch = "wasm32")]
    {
        let _ = tx.send(PortalJobMsg::InstallFinished {
            repo: plugin.repo,
            name: plugin.name,
            result: Err("plugin downloads are unavailable in browser builds".into()),
        });
    }
}

fn start_remove_repo(app: &mut SoundApp, repo: &str, name: &str) {
    if app.studio_tools.portal.rx.is_some() {
        return;
    }
    let repo_s = repo.to_string();
    let name_s = name.to_string();
    app.studio_tools.portal.busy_repo = Some(repo_s.clone());
    app.studio_tools.portal.status = format!("Removing {name_s}...");
    let (tx, rx) = channel();
    app.studio_tools.portal.rx = Some(rx);
    std::thread::spawn(move || {
        let res = remove_plugin_blocking(&repo_s, &portal_vst3_dir(), &portal_clap_dir());
        let _ = tx.send(PortalJobMsg::RemoveFinished { repo: repo_s, name: name_s, result: res });
    });
}

fn remove_plugin_blocking(repo: &str, vst3_root: &Path, clap_root: &Path) -> Result<(), String> {
    let vst3_dir = vst3_root.join(repo);
    if vst3_dir.exists() {
        std::fs::remove_dir_all(&vst3_dir).map_err(|e| format!("remove {}: {e}", vst3_dir.display()))?;
    }
    let clap_dir = clap_root.join(repo);
    if clap_dir.exists() {
        std::fs::remove_dir_all(&clap_dir).map_err(|e| format!("remove {}: {e}", clap_dir.display()))?;
    }
    Ok(())
}

/// Renders the built-in Open-Source Plugin Portal tab inside Studio Utilities.
pub(crate) fn show_tab(app: &mut SoundApp, ui: &mut Ui) {
    let t = Tokens::current();
    // Auto-sync once when the user first opens the Plugin Portal tab.
    if !app.studio_tools.portal.catalog_synced && !app.studio_tools.portal.refreshing && app.studio_tools.portal.rx.is_none() {
        start_refresh(app);
    }

    portal_header_ui(app, ui, &t);
    ui.add_space(4.0);
    portal_filter_bar_ui(app, ui);
    if !app.studio_tools.portal.status.is_empty() {
        ui.label(RichText::new(&app.studio_tools.portal.status).small().color(t.accent));
    }
    ui.separator();
    portal_list_ui(app, ui, &t);
}

fn portal_header_ui(app: &mut SoundApp, ui: &mut Ui, t: &Tokens) {
    let busy = app.studio_tools.portal.rx.is_some();
    let updates = app.studio_tools.portal.updates_count();
    let installed_n = app.studio_tools.portal.installed.len();
    ui.horizontal_wrapped(|ui| {
        ui.heading("Open-Source Plugin Portal (SWTDR34MZ / P0RT4L)");
        ui.label(RichText::new(format!("{} catalog · {} installed", app.studio_tools.portal.catalog.len(), installed_n)).small().color(t.text_dim));
    });
    ui.label(
        RichText::new(format!(
            "One-click install, update, and remove free VST3/CLAP synths, drums, and FX directly into {} (no admin rights needed).",
            portal_vst3_dir().display()
        ))
        .small()
        .color(t.text_dim),
    );
    ui.horizontal_wrapped(|ui| {
        if ui.add_enabled(!busy, egui::Button::new("Refresh Catalog")).clicked() {
            start_refresh(app);
        }
        if updates > 0 && ui.add_enabled(!busy, egui::Button::new(format!("Update All ({updates})"))).clicked() {
            let repos: Vec<String> =
                app.studio_tools.portal.catalog.iter().filter(|p| app.studio_tools.portal.has_update(p)).map(|p| p.repo.clone()).collect();
            app.studio_tools.portal.pending_batch = repos;
            if let Some(first) = app.studio_tools.portal.pending_batch.pop() {
                start_install_repo(app, &first);
            }
        }
        if ui.button("Rescan VST3 Plugins").clicked() {
            trigger_plugin_rescan(app);
            app.studio_tools.portal.status = "Triggered background VST3 plugin rescan.".into();
        }
        if ui.button("Open Portal Website").clicked() {
            ui.ctx().open_url(egui::OpenUrl::new_tab(PORTAL_HOME_URL));
        }
    });
}

fn portal_filter_bar_ui(app: &mut SoundApp, ui: &mut Ui) {
    ui.horizontal_wrapped(|ui| {
        ui.label("Search:");
        ui.add(egui::TextEdit::singleline(&mut app.studio_tools.portal.query).hint_text("Synth, drum, reverb, bass, delay...").desired_width(210.0));
        for f in PortalFilter::ALL {
            if ui.selectable_label(app.studio_tools.portal.filter == f, f.label()).clicked() {
                app.studio_tools.portal.filter = f;
            }
        }
    });
}

fn portal_list_ui(app: &mut SoundApp, ui: &mut Ui, t: &Tokens) {
    let q = app.studio_tools.portal.query.trim().to_ascii_lowercase();
    let filter = app.studio_tools.portal.filter;
    let busy = app.studio_tools.portal.rx.is_some();
    let busy_repo = app.studio_tools.portal.busy_repo.clone();
    let mut action_install: Option<String> = None;
    let mut action_remove: Option<(String, String)> = None;
    let mut action_load: Option<(String, String, PortalCategory, InstalledRecord)> = None;

    let visible: Vec<usize> = app
        .studio_tools
        .portal
        .catalog
        .iter()
        .enumerate()
        .filter(|(_, p)| matches_filter(&app.studio_tools.portal, p, filter, &q))
        .map(|(i, _)| i)
        .collect();

    if visible.is_empty() {
        ui.label(RichText::new("No plugins match the current filter.").color(t.text_dim));
        return;
    }

    egui::ScrollArea::vertical().id_salt("plugin_portal_scroll").show(ui, |ui| {
        for idx in visible {
            let Some(p) = app.studio_tools.portal.catalog.get(idx) else { continue };
            let installed = app.studio_tools.portal.installed.get(&p.repo);
            let has_upd = app.studio_tools.portal.has_update(p);
            let is_this_busy = busy_repo.as_deref() == Some(p.repo.as_str());

            ui.group(|ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&p.name).strong());
                    let cat_col = match p.category {
                        PortalCategory::Synth => t.accent,
                        PortalCategory::Drum => Color32::from_rgb(235, 165, 65),
                        PortalCategory::Fx => Color32::from_rgb(120, 210, 150),
                    };
                    ui.label(RichText::new(format!("[{}]", p.category.label())).small().color(cat_col));
                    if !p.latest_version.is_empty() {
                        ui.label(RichText::new(&p.latest_version).small().color(t.text_dim));
                    }
                    if let Some(rec) = installed {
                        let lbl =
                            if has_upd { format!("Installed ({}) - Update available", rec.version) } else { format!("Installed ({})", rec.version) };
                        let col = if has_upd { Color32::from_rgb(240, 190, 70) } else { t.meter_green };
                        ui.label(RichText::new(lbl).small().color(col));
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("Repo").on_hover_text(&p.repo_url).clicked() {
                            ui.ctx().open_url(egui::OpenUrl::new_tab(&p.repo_url));
                        }
                        if is_this_busy {
                            ui.label(RichText::new("Working...").small().color(t.accent));
                        } else if let Some(rec) = installed {
                            if ui.add_enabled(!busy, egui::Button::new("Remove").small()).clicked() {
                                action_remove = Some((p.repo.clone(), p.name.clone()));
                            }
                            let btn = if has_upd { "Update" } else { "Reinstall" };
                            if ui.add_enabled(!busy, egui::Button::new(btn).small()).clicked() {
                                action_install = Some(p.repo.clone());
                            }
                            let load_lbl = if p.category == PortalCategory::Fx { "Add FX to Track" } else { "Load to Rack" };
                            if ui
                                .add_enabled(
                                    !busy,
                                    egui::Button::new(RichText::new(load_lbl).small().color(Color32::WHITE)).fill(Color32::from_rgb(44, 118, 84)),
                                )
                                .on_hover_text("Load this plugin directly onto the active track / Rack slot and open its UI")
                                .clicked()
                            {
                                action_load = Some((p.repo.clone(), p.name.clone(), p.category, rec.clone()));
                            }
                        } else if ui.add_enabled(!busy, egui::Button::new("Install").small()).clicked() {
                            action_install = Some(p.repo.clone());
                        }
                    });
                });
                ui.label(RichText::new(&p.summary).small().color(t.text_dim));
            });
        }
    });

    if let Some((repo, name, category, rec)) = action_load {
        load_portal_plugin_to_rack(app, &repo, &name, category, &rec);
    } else if let Some(repo) = action_install {
        start_install_repo(app, &repo);
    } else if let Some((repo, name)) = action_remove {
        start_remove_repo(app, &repo, &name);
    }
}

/// Resolves an installed Plugin Portal entry to its hosted SoundCraft plugin ID (`vst3:...` or
/// `clap:...`), loading its bundle on-demand if the background scan has not picked it up yet.
pub(crate) fn resolve_installed_plugin_id(repo: &str, name: &str, rec: &InstalledRecord) -> Option<(String, bool)> {
    let repo_dir_vst3 = portal_vst3_dir().join(repo);
    let repo_dir_clap = portal_clap_dir().join(repo);
    let norm_name = name.trim().to_ascii_lowercase();

    // 1. Check already-cached VST3 descriptors (match by repo folder path first, then by name).
    if let Some(list) = soundcraft_vst3_host::cached() {
        if let Some(d) = list.iter().find(|d| d.path.starts_with(&repo_dir_vst3)) {
            return Some((d.id.clone(), d.is_instrument));
        }
        if let Some(d) = list.iter().find(|d| d.name.trim().eq_ignore_ascii_case(&norm_name)) {
            return Some((d.id.clone(), d.is_instrument));
        }
    }

    // 2. Check already-cached CLAP descriptors.
    if let Some(list) = soundcraft_clap_host::cached() {
        if let Some(d) = list.iter().find(|d| d.path.starts_with(&repo_dir_clap)) {
            return Some((d.id.clone(), d.is_instrument));
        }
        if let Some(d) = list.iter().find(|d| d.name.trim().eq_ignore_ascii_case(&norm_name)) {
            return Some((d.id.clone(), d.is_instrument));
        }
    }

    // 3. On-demand bundle load from disk so newly installed plugins work immediately without waiting for rescan.
    for bundle in &rec.bundles {
        let low = bundle.to_ascii_lowercase();
        if low.ends_with(".vst3") {
            let p = repo_dir_vst3.join(bundle);
            if let Ok(descs) = soundcraft_vst3_host::load_bundle(&p)
                && let Some(d) = descs.first()
            {
                return Some((d.id.clone(), d.is_instrument));
            }
        } else if low.ends_with(".clap") {
            let p = repo_dir_clap.join(bundle);
            if let Ok(descs) = soundcraft_clap_host::load_bundle(&p)
                && let Some(d) = descs.first()
            {
                return Some((d.id.clone(), d.is_instrument));
            }
        }
    }
    None
}

/// Loads an installed Portal plugin onto the active track (creating an Instrument track if needed
/// for Synths/Drums) and opens the Rack Workstation so the user can tweak and play it right away.
pub(crate) fn load_portal_plugin_to_rack(app: &mut SoundApp, repo: &str, name: &str, category: PortalCategory, rec: &InstalledRecord) {
    let Some((plugin_id, detected_inst)) = resolve_installed_plugin_id(repo, name, rec) else {
        let msg = format!("Could not load `{name}` bundle yet — click Rescan VST3 Plugins and retry.");
        app.studio_tools.portal.status = msg.clone();
        app.rack.status = msg;
        return;
    };

    let want_inst = detected_inst || category != PortalCategory::Fx;
    let target_tid = if want_inst {
        let active = crate::rack::active_track(app);
        match active {
            Some(tid) if app.engine.session().track(tid).is_some_and(|tr| tr.kind == soundcraft_model::TrackKind::Instrument) => tid,
            _ => {
                // Auto-create a fresh Instrument track when no Instrument track is selected.
                match app
                    .engine
                    .execute("rack.create_instrument", &serde_json::json!({"name": name, "instrument": "subtractive_synth", "fx": ["rack_utility"]}))
                {
                    Ok(v) => soundcraft_model::TrackId(v["track"].as_u64().unwrap_or(0)),
                    Err(e) => {
                        app.studio_tools.portal.status = format!("Could not create Instrument track: {e}");
                        return;
                    }
                }
            }
        }
    } else {
        match crate::rack::active_track(app) {
            Some(tid) => tid,
            None => match app.engine.execute("track.new", &serde_json::json!({"name": "FX Track", "kind": "audio"})) {
                Ok(_) => match app.engine.session().tracks.last().map(|t| t.id) {
                    Some(id) => id,
                    None => return,
                },
                Err(e) => {
                    app.studio_tools.portal.status = format!("Could not create track: {e}");
                    return;
                }
            },
        }
    };

    if want_inst {
        match app.engine.execute("mix.instrument", &serde_json::json!({"track": target_tid.0, "plugin": plugin_id})) {
            Ok(_) => {
                let _ = app.engine.execute("mix.input_monitor", &serde_json::json!({"tracks": [target_tid.0], "value": true}));
                app.rack.locked_track = Some(target_tid);
                app.rack.open = true;
                app.rack.active_tab = crate::rack::RackTab::DeviceRack;
                let msg = format!("Loaded `{name}` into Instrument slot on track {}.", target_tid.0);
                app.studio_tools.portal.status = msg.clone();
                app.rack.status = msg;
                app.show_plugin_window((target_tid, soundcraft_mix::INSTRUMENT_SLOT), false);
            }
            Err(e) => {
                // Fallback: some synths declare Fx subcategory in VST3; insert into first free insert slot instead.
                if let Some(free) = app.engine.session().track(target_tid).and_then(|tr| tr.mixer.inserts.iter().position(Option::is_none))
                    && app.engine.execute("mix.insert", &serde_json::json!({"track": target_tid.0, "slot": free, "plugin": plugin_id})).is_ok()
                {
                    app.rack.locked_track = Some(target_tid);
                    app.rack.open = true;
                    app.rack.active_tab = crate::rack::RackTab::DeviceRack;
                    let msg = format!("Loaded `{name}` into FX slot {} on track {}.", (b'A' + free as u8) as char, target_tid.0);
                    app.studio_tools.portal.status = msg.clone();
                    app.rack.status = msg;
                    app.show_plugin_window((target_tid, free), false);
                } else {
                    let msg = format!("Failed to load `{name}`: {e}");
                    app.studio_tools.portal.status = msg.clone();
                    app.rack.status = msg;
                }
            }
        }
    } else if let Some(free) = app.engine.session().track(target_tid).and_then(|tr| tr.mixer.inserts.iter().position(Option::is_none)) {
        match app.engine.execute("mix.insert", &serde_json::json!({"track": target_tid.0, "slot": free, "plugin": plugin_id})) {
            Ok(_) => {
                app.rack.locked_track = Some(target_tid);
                app.rack.open = true;
                app.rack.active_tab = crate::rack::RackTab::DeviceRack;
                let msg = format!("Added `{name}` to FX slot {} on track {}.", (b'A' + free as u8) as char, target_tid.0);
                app.studio_tools.portal.status = msg.clone();
                app.rack.status = msg;
                app.show_plugin_window((target_tid, free), false);
            }
            Err(e) => {
                let msg = format!("Failed to add `{name}`: {e}");
                app.studio_tools.portal.status = msg.clone();
                app.rack.status = msg;
            }
        }
    } else {
        let msg = "All 10 FX insert slots on the selected track are full.".to_string();
        app.studio_tools.portal.status = msg.clone();
        app.rack.status = msg;
    }
}

fn matches_filter(state: &PluginPortalState, p: &PortalPlugin, filter: PortalFilter, q: &str) -> bool {
    let cat_ok = match filter {
        PortalFilter::All => true,
        PortalFilter::Synth => p.category == PortalCategory::Synth,
        PortalFilter::Drum => p.category == PortalCategory::Drum,
        PortalFilter::Fx => p.category == PortalCategory::Fx,
        PortalFilter::Installed => state.installed.contains_key(&p.repo),
        PortalFilter::Updates => state.has_update(p),
    };
    if !cat_ok {
        return false;
    }
    if q.is_empty() {
        return true;
    }
    p.name.to_ascii_lowercase().contains(q)
        || p.repo.to_ascii_lowercase().contains(q)
        || p.summary.to_ascii_lowercase().contains(q)
        || p.category.label().to_ascii_lowercase().contains(q)
}

// ---- Network catalog sync & archive extraction (native) -----------------------------------------

#[cfg(not(target_arch = "wasm32"))]
fn http_agent() -> ureq::Agent {
    let cfg =
        ureq::Agent::config_builder().timeout_global(Some(std::time::Duration::from_secs(120))).user_agent("SoundCraft-ASIO-Portal/1.2").build();
    ureq::Agent::new_with_config(cfg)
}

#[cfg(not(target_arch = "wasm32"))]
fn fetch_live_catalog() -> Result<Vec<PortalPlugin>, String> {
    let agent = http_agent();
    let mut resp = agent.get(RELEASES_JSON_URL).call().map_err(|e| format!("HTTP GET failed: {e}"))?;
    let body = resp.body_mut().read_to_string().map_err(|e| format!("read body failed: {e}"))?;
    merge_releases_json(&body, builtin_catalog())
}

/// Merges `https://swtdr34mz-afk.github.io/releases.json` into a base catalog, updating tags and
/// platform download URLs and discovering any newly published VST/CLAP repos.
pub fn merge_releases_json(json_text: &str, mut base: Vec<PortalPlugin>) -> Result<Vec<PortalPlugin>, String> {
    let root: serde_json::Value = serde_json::from_str(json_text).map_err(|e| format!("invalid releases.json: {e}"))?;
    let Some(repos) = root.get("repos").and_then(serde_json::Value::as_object) else {
        return Err("missing `repos` object in releases.json".into());
    };
    let mut known: HashSet<String> = HashSet::new();
    for p in &mut base {
        known.insert(p.repo.clone());
        if let Some(entry) = repos.get(&p.repo) {
            apply_release_entry(p, entry);
        }
    }
    // Discover newly published repos that ship desktop plugin archives (skip P0RT4L & firmware-only).
    for (repo_name, entry) in repos {
        if known.contains(repo_name) || repo_name.eq_ignore_ascii_case("P0RT4L") {
            continue;
        }
        let Some(url) = pick_platform_asset(entry) else {
            continue;
        };
        let tag = entry.get("tag").and_then(serde_json::Value::as_str).unwrap_or("").to_string();
        let date = entry.get("date").and_then(serde_json::Value::as_str).unwrap_or("").to_string();
        base.push(PortalPlugin {
            repo: repo_name.clone(),
            name: repo_name.replace(['-', '_'], " "),
            category: infer_category(repo_name),
            summary: "Free community VST3/CLAP plugin from the SWTDR34MZ catalog.".into(),
            latest_version: tag,
            download_url: url,
            release_date: date,
            repo_url: format!("https://github.com/swtdr34mz-afk/{repo_name}"),
        });
    }
    Ok(base)
}

fn apply_release_entry(p: &mut PortalPlugin, entry: &serde_json::Value) {
    if let Some(tag) = entry.get("tag").and_then(serde_json::Value::as_str)
        && !tag.is_empty()
    {
        p.latest_version = tag.to_string();
    }
    if let Some(date) = entry.get("date").and_then(serde_json::Value::as_str) {
        p.release_date = date.to_string();
    }
    if let Some(url) = pick_platform_asset(entry) {
        p.download_url = url;
    }
}

fn pick_platform_asset(entry: &serde_json::Value) -> Option<String> {
    let assets = entry.get("assets").and_then(serde_json::Value::as_object)?;
    let want_suffix = if cfg!(target_os = "windows") {
        "windows.zip"
    } else if cfg!(target_os = "macos") {
        "macos.zip"
    } else {
        "linux.tar.gz"
    };
    for (name, url_val) in assets {
        if name.to_ascii_lowercase().ends_with(want_suffix)
            && let Some(u) = url_val.as_str()
        {
            return Some(u.to_string());
        }
    }
    None
}

fn infer_category(repo: &str) -> PortalCategory {
    let u = repo.to_ascii_uppercase();
    if u.contains("DRUM") || u.contains("KICK") || u.contains("BEAT") {
        PortalCategory::Drum
    } else if u.contains("REVERB") || u.contains("DELAY") || u.contains("FX") || u.contains("RAUM") {
        PortalCategory::Fx
    } else {
        PortalCategory::Synth
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn resolve_github_latest_zip(agent: &ureq::Agent, repo: &str) -> Result<(String, String), String> {
    let api_url = format!("https://api.github.com/repos/swtdr34mz-afk/{repo}/releases/latest");
    let mut resp = agent.get(&api_url).call().map_err(|e| format!("GitHub API request failed: {e}"))?;
    let body = resp.body_mut().read_to_string().map_err(|e| format!("read GitHub API body: {e}"))?;
    let v: serde_json::Value = serde_json::from_str(&body).map_err(|e| format!("parse GitHub API JSON: {e}"))?;
    let tag = v.get("tag_name").and_then(serde_json::Value::as_str).unwrap_or("latest").to_string();
    let suffix = if cfg!(target_os = "windows") { "windows.zip" } else { "macos.zip" };
    let assets = v.get("assets").and_then(serde_json::Value::as_array).ok_or_else(|| "release has no assets".to_string())?;
    for a in assets {
        let name = a.get("name").and_then(serde_json::Value::as_str).unwrap_or("");
        if name.to_ascii_lowercase().ends_with(suffix)
            && let Some(url) = a.get("browser_download_url").and_then(serde_json::Value::as_str)
        {
            return Ok((tag, url.to_string()));
        }
    }
    Err(format!("no `{suffix}` release asset found for `{repo}`"))
}

#[cfg(not(target_arch = "wasm32"))]
fn install_plugin_blocking(plugin: &PortalPlugin, vst3_root: &Path, clap_root: &Path) -> Result<InstalledRecord, String> {
    let agent = http_agent();
    let (version, url) = if plugin.download_url.to_ascii_lowercase().ends_with(".zip") {
        (if plugin.latest_version.is_empty() { "latest".to_string() } else { plugin.latest_version.clone() }, plugin.download_url.clone())
    } else {
        resolve_github_latest_zip(&agent, &plugin.repo)?
    };

    let tmp_dir = vst3_root.join(".tmp");
    std::fs::create_dir_all(&tmp_dir).map_err(|e| format!("create temp dir: {e}"))?;
    let tmp_zip = tmp_dir.join(format!("{}.zip", plugin.repo));

    let mut resp = agent.get(&url).call().map_err(|e| format!("download failed: {e}"))?;
    let mut reader = std::io::Read::take(resp.body_mut().as_reader(), MAX_DOWNLOAD_BYTES);
    let mut out_file = std::fs::File::create(&tmp_zip).map_err(|e| format!("create temp zip: {e}"))?;
    let copied = std::io::copy(&mut reader, &mut out_file).map_err(|e| format!("write temp zip: {e}"))?;
    drop(out_file);
    if copied == 0 {
        let _ = std::fs::remove_file(&tmp_zip);
        return Err("downloaded archive was empty".into());
    }

    let bundles = extract_plugin_zip(&tmp_zip, &vst3_root.join(&plugin.repo), &clap_root.join(&plugin.repo));
    let _ = std::fs::remove_file(&tmp_zip);
    let bundles = bundles?;
    if bundles.is_empty() {
        return Err("archive contained no .vst3 or .clap plugin bundles".into());
    }

    Ok(InstalledRecord { version, bundles, installed_at: chrono::Utc::now().to_rfc3339() })
}

/// Safely extracts all `.vst3` and `.clap` bundles from a zip archive into target plugin folders.
/// Rejects path traversal via `ZipFile::enclosed_name`.
#[cfg(not(target_arch = "wasm32"))]
pub fn extract_plugin_zip(zip_path: &Path, vst3_dest: &Path, clap_dest: &Path) -> Result<Vec<String>, String> {
    let file = std::fs::File::open(zip_path).map_err(|e| format!("open zip: {e}"))?;
    let mut archive = zip::ZipArchive::new(file).map_err(|e| format!("invalid zip archive: {e}"))?;
    let mut bundles_found: HashSet<String> = HashSet::new();

    if vst3_dest.exists() {
        let _ = std::fs::remove_dir_all(vst3_dest);
    }

    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(|e| format!("zip entry {i}: {e}"))?;
        let Some(rel) = entry.enclosed_name() else {
            continue;
        };
        let Some((is_vst3, bundle_name, sub_path)) = split_bundle_relpath(&rel) else {
            continue;
        };
        bundles_found.insert(bundle_name.clone());
        let base_dest = if is_vst3 { vst3_dest } else { clap_dest };
        let target = base_dest.join(&bundle_name).join(&sub_path);
        if entry.is_dir() {
            std::fs::create_dir_all(&target).map_err(|e| format!("mkdir {}: {e}", target.display()))?;
        } else {
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent).map_err(|e| format!("mkdir {}: {e}", parent.display()))?;
            }
            let mut dst = std::fs::File::create(&target).map_err(|e| format!("create {}: {e}", target.display()))?;
            std::io::copy(&mut entry, &mut dst).map_err(|e| format!("extract {}: {e}", target.display()))?;
        }
    }

    let mut list: Vec<String> = bundles_found.into_iter().collect();
    list.sort();
    Ok(list)
}

/// Finds the first `.vst3` or `.clap` path component in `rel` and returns
/// `(is_vst3, bundle_name, remainder_inside_bundle)`.
fn split_bundle_relpath(rel: &Path) -> Option<(bool, String, PathBuf)> {
    let comps: Vec<String> = rel
        .components()
        .filter_map(|c| match c {
            std::path::Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    for (idx, part) in comps.iter().enumerate() {
        let lower = part.to_ascii_lowercase();
        if lower.ends_with(".vst3") || lower.ends_with(".clap") {
            let is_vst3 = lower.ends_with(".vst3");
            let mut sub = PathBuf::new();
            for rest in comps.iter().skip(idx + 1) {
                sub.push(rest);
            }
            return Some((is_vst3, part.clone(), sub));
        }
    }
    None
}

// ---- Curated offline fallback catalog (updated live from releases.json) -------------------------

fn make_entry(repo: &str, name: &str, category: PortalCategory, summary: &str) -> PortalPlugin {
    PortalPlugin {
        repo: repo.to_string(),
        name: name.to_string(),
        category,
        summary: summary.to_string(),
        latest_version: String::new(),
        download_url: format!("https://github.com/swtdr34mz-afk/{repo}/releases/latest"),
        release_date: String::new(),
        repo_url: format!("https://github.com/swtdr34mz-afk/{repo}"),
    }
}

fn builtin_catalog() -> Vec<PortalPlugin> {
    vec![
        // Synths
        make_entry(
            "BA-55-VST",
            "BA-55",
            PortalCategory::Synth,
            "Mono acid bassline synthesizer with resonant filter, 64-step sequencer, and built-in FX.",
        ),
        make_entry(
            "OBERBUERGERMEISTER",
            "OBERBUERGERMEISTER",
            PortalCategory::Synth,
            "Classic analog-style polyphonic synthesizer with dual oscillators and lush pads.",
        ),
        make_entry("DOPPELKOPF", "DOPPELKOPF", PortalCategory::Synth, "Dual-engine hybrid synthesizer built for layered leads and deep bass."),
        make_entry(
            "GELENKBUSFAHRER",
            "GELENKBUSFAHRER",
            PortalCategory::Synth,
            "Fader monosynth with locked sub-oscillator, 24 dB filter, arp, and 64-step sequencer.",
        ),
        make_entry(
            "FR4NKY",
            "FR4NKY",
            PortalCategory::Synth,
            "Modular monster synth lab combining oscillators, filters, mods, and FX across engines.",
        ),
        make_entry(
            "Matratze",
            "MATRATZE",
            PortalCategory::Synth,
            "Semi-modular paraphonic/polyphonic 4-VCO synth with dual stereo ladder filters and 74 patch points.",
        ),
        make_entry(
            "PROBLEM-6-VST",
            "PROBLEM 6",
            PortalCategory::Synth,
            "6-voice vintage-inspired analog polysynth with cross-mod, poly-mod, and onboard effects.",
        ),
        make_entry("CRUISE", "CRUISE", PortalCategory::Synth, "Polysynth focused on classic chorus pads, brass, and retro keys."),
        make_entry("SOLARIUM-23A", "SOLARIUM-23A", PortalCategory::Synth, "West-coast / dual-oscillator analog-modeled experimental synthesizer."),
        make_entry("SAUNA", "SAUNA", PortalCategory::Synth, "Warm analog polyphonic synth with lush stereo modulation."),
        make_entry("DROHNE", "DROHNE", PortalCategory::Synth, "Multi-oscillator drone and dark atmospheric texture generator."),
        make_entry("HOLZWEG", "HOLZWEG", PortalCategory::Synth, "Woody physical-modeling and resonant filter synthesizer."),
        make_entry("U-BOOT", "U-BOOT", PortalCategory::Synth, "Deep sub-bass and low-frequency industrial synthesizer."),
        make_entry("SUEDPOL-1A", "SUEDPOL 1A", PortalCategory::Synth, "Classic mono lead/bass synth with punchy envelopes and arpeggiator."),
        make_entry("REEVES", "REEVES", PortalCategory::Synth, "Expressive polyphonic synthesizer with vintage filter character."),
        make_entry("FAKE5", "F1VE", PortalCategory::Synth, "5-voice classic analog polyphonic synthesizer."),
        make_entry("PEEK", "PIPAPO", PortalCategory::Synth, "Hybrid wavetable and analog-filter polyphonic synthesizer."),
        make_entry("GALA_SH-1T", "SCH1T", PortalCategory::Synth, "Punchy single-oscillator mono synth with sub and step sequencer."),
        make_entry("HOLYMOLY", "HOLYMOLY", PortalCategory::Synth, "Polyphonic synth with rich unison detune and chorus."),
        make_entry("TREEGONE", "TREEGONE", PortalCategory::Synth, "3-oscillator polyphonic synth with classic ladder filter."),
        make_entry("HYDRATE", "DURST", PortalCategory::Synth, "Wavetable and morphing digital synthesizer with deep modulation matrix."),
        make_entry("HARTERMIST", "HARTERMIST", PortalCategory::Synth, "Aggressive FM and industrial bass/lead synthesizer."),
        make_entry(
            "Konsequent-37",
            "KONSEQUENT 73",
            PortalCategory::Synth,
            "Paraphonic dual-oscillator bass and lead synth with multidrive ladder filter.",
        ),
        make_entry("ULIS-DMNA", "HERRIN", PortalCategory::Synth, "Classic dual-filter polyphonic analog synthesizer."),
        make_entry("FIKH-ST", "FIKH-ST", PortalCategory::Synth, "Gritty digital/FM groove synthesizer with built-in sequencer."),
        make_entry("JD-NEIN", "JEIN", PortalCategory::Synth, "90s-inspired 4-layer digital-analog hybrid synthesizer."),
        make_entry("DR34MLESS", "DR34MLESS", PortalCategory::Synth, "Dark ambient and cinematic polyphonic synthesizer."),
        make_entry("SCHULTZ", "SCHULTZ", PortalCategory::Synth, "Compact analog-style monosynth with sharp envelopes."),
        make_entry("PROBLEM-12", "PROBLEM 12", PortalCategory::Synth, "12-voice hybrid polysynth with dual filters and deep modulation."),
        make_entry("UNFASSBAR-M", "UNFASSBAR M", PortalCategory::Synth, "Multi-timbral wavetable synthesizer with gritty vintage DAC character."),
        make_entry("SUPER-GEMEIN", "SUPER GEMEIN", PortalCategory::Synth, "Binaural analog-style super-saw polyphonic synthesizer."),
        make_entry("SUPERLOVA", "SUPERLOVA", PortalCategory::Synth, "Virtual-analog polysynth with multi-FX and arpeggiator."),
        make_entry("KIRRE", "KIRRE", PortalCategory::Synth, "Chaotic glitch and percussive synth engine."),
        make_entry("YR-1998", "YR-1998", PortalCategory::Synth, "Late-90s trance and industrial virtual-analog polysynth."),
        make_entry("OASE", "OASE", PortalCategory::Synth, "Lush evolving pad and vector-style synthesizer."),
        // Drums
        make_entry(
            "MF-FRANZB-R",
            "MF FRANZBAER",
            PortalCategory::Drum,
            "Analog-style drum machine with punchy kicks, snares, and metallic percussion.",
        ),
        make_entry("COLLAPSE-VST", "COLLAPSE", PortalCategory::Drum, "Heavy industrial and distorted percussion drum synthesizer."),
        make_entry(
            "DRUMFRUIT",
            "DRUMFRUIT INSECT",
            PortalCategory::Drum,
            "FM and physical-modeling drum machine for aggressive electronic and hybrid kits.",
        ),
        make_entry("HEXENKESSEL", "HEXENKESSEL", PortalCategory::Drum, "Dark multi-voice drum synthesizer with individual voice shaping."),
        make_entry("HD-0815", "HD-0815", PortalCategory::Drum, "Classic analog rhythm machine with snappy kicks and crisp hi-hats."),
        make_entry("DAMPF", "DAMPF", PortalCategory::Drum, "Hard-hitting industrial drum synth with saturation and drive."),
        make_entry("PILSNER-23", "PILSNER-23", PortalCategory::Drum, "Groovebox drum synth with step sequencer and punchy transient shaping."),
        make_entry("T000R", "T000R!", PortalCategory::Drum, "Hybrid percussion and sub-kick synthesizer."),
        make_entry("HERZRASEN", "HERZRASEN", PortalCategory::Drum, "High-tempo electronic and breakbeat drum machine."),
        make_entry("DAUERWELLE", "DAUERWELLE", PortalCategory::Drum, "Wavetable percussion and synthetic drum generator."),
        // FX
        make_entry("SCHALL-RAUM", "SCHALL&RAUM", PortalCategory::Fx, "Algorithmic studio reverb and spatial ambience processor."),
        make_entry("DRECKSCHLEUDER", "DRECKSCHLEUDER", PortalCategory::Fx, "Multi-stage distortion, bitcrush, and dirt saturation unit."),
        make_entry("REPLIKANT", "REPLIKANT", PortalCategory::Fx, "Stereo tape and digital delay processor with modulation."),
        make_entry("TIMEZONE", "TIMEZONE", PortalCategory::Fx, "Creative rhythmic delay, pitch-shift, and time-modulation FX unit."),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;

    #[test]
    fn parses_releases_json_and_picks_platform_asset() {
        let sample = r#"{
            "generated": "2026-12-17T00:00:00Z",
            "repos": {
                "TIMEZONE": {
                    "tag": "v0.1.14",
                    "date": "2026-12-15T10:00:00Z",
                    "assets": {
                        "TIMEZONE-0.1.14-Windows.zip": "https://example.invalid/TIMEZONE-Windows.zip",
                        "TIMEZONE-0.1.14-macOS.zip": "https://example.invalid/TIMEZONE-macOS.zip",
                        "TIMEZONE-0.1.14-Linux.tar.gz": "https://example.invalid/TIMEZONE-Linux.tar.gz"
                    }
                },
                "NEW-METAL-FX": {
                    "tag": "v1.0.0",
                    "date": "2026-12-17T00:00:00Z",
                    "assets": {
                        "NEW-METAL-FX-1.0.0-Windows.zip": "https://example.invalid/NEW-Windows.zip",
                        "NEW-METAL-FX-1.0.0-macOS.zip": "https://example.invalid/NEW-macOS.zip",
                        "NEW-METAL-FX-1.0.0-Linux.tar.gz": "https://example.invalid/NEW-Linux.tar.gz"
                    }
                },
                "FM1-FIRMWARE-ONLY": {
                    "tag": "v0.5.0",
                    "assets": {
                        "fw.fwsc": "https://example.invalid/fw.fwsc"
                    }
                }
            }
        }"#;

        let merged = merge_releases_json(sample, builtin_catalog()).expect("valid json");
        let tz = merged.iter().find(|p| p.repo == "TIMEZONE").expect("TIMEZONE present");
        assert_eq!(tz.latest_version, "v0.1.14");
        assert!(tz.download_url.contains("example.invalid/TIMEZONE-"));

        // Newly published desktop plugin auto-discovered; firmware-only repo ignored.
        assert!(merged.iter().any(|p| p.repo == "NEW-METAL-FX" && p.category == PortalCategory::Fx));
        assert!(!merged.iter().any(|p| p.repo == "FM1-FIRMWARE-ONLY"));
    }

    #[test]
    fn extracts_vst3_bundle_safely_and_blocks_zip_slip() {
        let base = std::env::temp_dir().join(format!("soundcraft-portal-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let zip_path = base.join("pkg.zip");
        {
            let f = std::fs::File::create(&zip_path).unwrap();
            let mut zw = zip::ZipWriter::new(f);
            let opts = zip::write::SimpleFileOptions::default();
            zw.start_file("TIMEZONE-Windows/README.md", opts).unwrap();
            zw.write_all(b"readme").unwrap();
            zw.start_file("TIMEZONE-Windows/TIMEZONE.vst3/Contents/x86_64-win/TIMEZONE.vst3", opts).unwrap();
            zw.write_all(b"fake-vst3-binary").unwrap();
            zw.start_file("../escape.vst3/evil.bin", opts).unwrap();
            zw.write_all(b"blocked").unwrap();
            zw.finish().unwrap();
        }
        let vst3_dest = base.join("vst3").join("TIMEZONE");
        let clap_dest = base.join("clap").join("TIMEZONE");
        let bundles = extract_plugin_zip(&zip_path, &vst3_dest, &clap_dest).unwrap();
        assert_eq!(bundles, vec!["TIMEZONE.vst3".to_string()]);
        assert!(vst3_dest.join("TIMEZONE.vst3/Contents/x86_64-win/TIMEZONE.vst3").is_file());
        assert!(!base.join("escape.vst3").exists());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn detects_update_available_when_remote_tag_differs() {
        let mut st = PluginPortalState {
            catalog: vec![PortalPlugin {
                repo: "TIMEZONE".into(),
                name: "TIMEZONE".into(),
                category: PortalCategory::Fx,
                summary: String::new(),
                latest_version: "v0.2.0".into(),
                download_url: String::new(),
                release_date: String::new(),
                repo_url: String::new(),
            }],
            installed: BTreeMap::from([(
                "TIMEZONE".into(),
                InstalledRecord { version: "v0.1.14".into(), bundles: vec!["TIMEZONE.vst3".into()], installed_at: String::new() },
            )]),
            ..PluginPortalState::default()
        };
        assert_eq!(st.updates_count(), 1);
        st.installed.get_mut("TIMEZONE").unwrap().version = "v0.2.0".into();
        assert_eq!(st.updates_count(), 0);
    }
}
