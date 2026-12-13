use eframe::egui;
use serde::Deserialize;
use std::{
    collections::HashMap,
    io::Read,
    process::{Command, Stdio},
    sync::mpsc::{self, Receiver, Sender},
    thread,
};

#[derive(Clone, Debug, Default, Deserialize)]
struct StoreApp {
    #[serde(alias = "package", alias = "package_name")]
    name: String,
    #[serde(default, alias = "title", alias = "display_name")]
    display_name: String,
    #[serde(default)]
    description: String,
    #[serde(default, alias = "icon_url", alias = "icon")]
    icon: String,
    #[serde(default)]
    category: String,
    #[serde(default)]
    aliases: Vec<String>,
    #[serde(default)]
    keywords: Vec<String>,
    #[serde(default = "default_source")]
    source: String,
    #[serde(default)]
    package_id: String,
    #[serde(default)]
    url: String,
}

fn default_source() -> String {
    "apt".into()
}

#[derive(Clone, Debug, Default)]
struct PackageApp {
    name: String,
    display_name: String,
    description: String,
    category: String,
    installed: bool,
    icon: Option<String>,
    source: String,
    package_id: String,
    url: String,
}

#[derive(Clone, Debug)]
enum BackgroundMessage {
    Store(Vec<StoreApp>),
    Action(String),
}

struct AptStoreApp {
    query: String,
    store_apps: Vec<StoreApp>,
    merged_apps: Vec<PackageApp>,
    selected: usize,
    receiver: Receiver<BackgroundMessage>,
    sender: Sender<BackgroundMessage>,
    action_running: bool,
    status: String,
    textures: HashMap<String, egui::TextureHandle>,
    category: String,
}

impl AptStoreApp {
    fn new(_cc: &eframe::CreationContext<'_>) -> Self {
        let (sender, receiver) = mpsc::channel();
        let store_sender = sender.clone();
        thread::spawn(move || {
            let apps = fetch_store()
                .or_else(|| parse_store_manifest(include_str!("../store/index.json")).ok())
                .unwrap_or_default();
            let _ = store_sender.send(BackgroundMessage::Store(apps));
        });

        Self {
            query: String::new(),
            store_apps: Vec::new(),
            merged_apps: Vec::new(),
            selected: 0,
            receiver,
            sender,
            action_running: false,
            status: "Carregando catalogo externo...".into(),
            textures: HashMap::new(),
            category: "Todos".into(),
        }
    }

    fn refresh_list(&mut self) {
        let q = normalize_text(&self.query);
        let mut results: Vec<(i32, PackageApp)> = Vec::new();

        for store in &self.store_apps {
            if self.category != "Todos"
                && normalize_text(&store.category) != normalize_text(&self.category)
            {
                continue;
            }

            let package_id = if store.package_id.is_empty() {
                store.name.clone()
            } else {
                store.package_id.clone()
            };
            let source = if store.source.is_empty() {
                "apt".into()
            } else {
                store.source.clone()
            };
            let searchable = normalize_text(
                &[
                    store.name.as_str(),
                    store.display_name.as_str(),
                    store.description.as_str(),
                    store.category.as_str(),
                    &store.aliases.join(" "),
                    &store.keywords.join(" "),
                ]
                .join(" "),
            );

            let score = if q.is_empty() {
                100
            } else {
                search_score(
                    &q,
                    &searchable,
                    &normalize_text(&store.name),
                    &normalize_text(&store.display_name),
                )
            };
            if q.is_empty() || score > 0 {
                results.push((
                    score,
                    PackageApp {
                        name: store.name.clone(),
                        display_name: if store.display_name.is_empty() {
                            store.name.clone()
                        } else {
                            store.display_name.clone()
                        },
                        description: store.description.clone(),
                        category: store.category.clone(),
                        installed: is_installed(&package_id, &source),
                        icon: (!store.icon.is_empty()).then(|| resolve_icon_url(&store.icon)),
                        source,
                        package_id,
                        url: store.url.clone(),
                    },
                ));
            }
        }

        results.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then_with(|| a.1.display_name.cmp(&b.1.display_name))
        });
        results.truncate(200);
        self.merged_apps = results.into_iter().map(|(_, app)| app).collect();
        self.selected = self.selected.min(self.merged_apps.len().saturating_sub(1));
    }

    fn run_action(&mut self, package: String, install: bool) {
        if self.action_running {
            return;
        }
        self.action_running = true;
        self.status = if install {
            format!("Instalando {package}...")
        } else {
            format!("Removendo {package}...")
        };
        let sender = self.sender.clone();
        let source = self
            .merged_apps
            .get(self.selected)
            .map(|app| app.source.clone())
            .unwrap_or_else(|| "apt".into());
        let package_id = self
            .merged_apps
            .get(self.selected)
            .map(|app| app.package_id.clone())
            .unwrap_or(package.clone());
        let url = self
            .merged_apps
            .get(self.selected)
            .map(|app| app.url.clone())
            .unwrap_or_default();
        thread::spawn(move || {
            let result = run_package_action(&source, &package_id, &url, install);
            let message = match result {
                Ok(output) if output.status.success() => format!(
                    "{} concluido: {}",
                    if install { "Instalacao" } else { "Remocao" },
                    package
                ),
                Ok(output) => format!("Erro: {}", String::from_utf8_lossy(&output.stderr).trim()),
                Err(error) => format!("Nao foi possivel executar o gerenciador: {error}"),
            };
            let _ = sender.send(BackgroundMessage::Action(message));
        });
    }

    fn load_icon(&mut self, ctx: &egui::Context, key: &str) -> Option<egui::TextureHandle> {
        if let Some(texture) = self.textures.get(key) {
            return Some(texture.clone());
        }
        if !key.starts_with("http://") && !key.starts_with("https://") {
            let bytes = std::fs::read(key).ok()?;
            let texture = texture_from_bytes(ctx, key, &bytes)?;
            self.textures.insert(key.to_string(), texture.clone());
            return Some(texture);
        }

        let ctx = ctx.clone();
        let key = key.to_string();
        let sender = self.sender.clone();
        thread::spawn(move || {
            if let Ok(response) = ureq::get(&key).call() {
                let mut bytes = Vec::new();
                if response.into_reader().read_to_end(&mut bytes).is_ok() {
                    let _ = sender.send(BackgroundMessage::Action(format!(
                        "ICON\0{}\0{}",
                        key,
                        base64(&bytes)
                    )));
                }
            }
            ctx.request_repaint();
        });
        None
    }
}

fn texture_from_bytes(
    ctx: &egui::Context,
    name: &str,
    bytes: &[u8],
) -> Option<egui::TextureHandle> {
    let image = image::load_from_memory(bytes).ok()?.to_rgba8();
    let size = [image.width() as usize, image.height() as usize];
    let color_image = egui::ColorImage::from_rgba_unmultiplied(size, image.as_raw());
    Some(ctx.load_texture(name, color_image, egui::TextureOptions::LINEAR))
}

fn base64(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let alphabet = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let a = chunk[0] as usize;
        let b = chunk.get(1).copied().unwrap_or(0) as usize;
        let c = chunk.get(2).copied().unwrap_or(0) as usize;
        let mut write = |value: u8| out.write_char(alphabet[value as usize] as char).unwrap();
        write((a >> 2) as u8);
        write((((a & 3) << 4) | (b >> 4)) as u8);
        write(if chunk.len() > 1 {
            ((b & 15) << 2) | (c >> 6)
        } else {
            64
        } as u8);
        write(if chunk.len() > 2 { c & 63 } else { 64 } as u8);
    }
    out
}

impl eframe::App for AptStoreApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        while let Ok(message) = self.receiver.try_recv() {
            match message {
                BackgroundMessage::Store(apps) => {
                    self.store_apps = apps;
                    self.status =
                        format!("Catalogo externo: {} aplicativos", self.store_apps.len());
                    self.refresh_list();
                }
                BackgroundMessage::Action(message) if message.starts_with("ICON\0") => {
                    let mut parts = message.splitn(3, '\0');
                    let _ = parts.next();
                    if let (Some(key), Some(encoded)) = (parts.next(), parts.next()) {
                        if let Ok(bytes) = unbase64(encoded) {
                            if let Some(texture) = texture_from_bytes(ctx, key, &bytes) {
                                self.textures.insert(key.to_string(), texture);
                            }
                        }
                    }
                }
                BackgroundMessage::Action(message) => {
                    self.action_running = false;
                    self.status = message;
                    let sender = self.sender.clone();
                    thread::spawn(move || {
                        let apps = fetch_store()
                            .or_else(|| {
                                parse_store_manifest(include_str!("../store/index.json")).ok()
                            })
                            .unwrap_or_default();
                        let _ = sender.send(BackgroundMessage::Store(apps));
                    });
                }
            }
        }

        egui::TopBottomPanel::top("header").show(ctx, |ui| {
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.heading("APT but Store");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let response = ui.text_edit_singleline(&mut self.query);
                    response.request_focus();
                    ui.label("Buscar:");
                });
            });
            ui.add_space(8.0);
        });

        egui::SidePanel::left("categories")
            .resizable(false)
            .exact_width(150.0)
            .show(ctx, |ui| {
                ui.add_space(12.0);
                ui.heading("Categorias");
                for category in [
                    "Todos",
                    "Desenvolvimento",
                    "Internet",
                    "Jogos",
                    "Midia",
                    "Escritorio",
                    "Sistema",
                    "Utilidades",
                ] {
                    if ui
                        .selectable_label(self.category == category, category)
                        .clicked()
                    {
                        self.category = category.to_string();
                        self.refresh_list();
                    }
                }
                if ui.button("Limpar filtros").clicked() {
                    self.category = "Todos".into();
                    self.query.clear();
                    self.refresh_list();
                }
            });

        egui::CentralPanel::default().show(ctx, |ui| {
            let old_query = self.query.clone();
            ui.horizontal(|ui| {
                ui.label(&self.status);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Atualizar").clicked() {
                        let sender = self.sender.clone();
                        thread::spawn(move || {
                            let apps = fetch_store()
                                .or_else(|| {
                                    parse_store_manifest(include_str!("../store/index.json")).ok()
                                })
                                .unwrap_or_default();
                            let _ = sender.send(BackgroundMessage::Store(apps));
                        });
                    }
                });
            });
            ui.separator();

            if old_query != self.query {
                self.refresh_list();
            }

            let mut install = None;
            let mut remove = None;
            egui::ScrollArea::vertical().show(ui, |ui| {
                let merged_apps = self.merged_apps.clone();
                for (index, app) in merged_apps.iter().enumerate() {
                    let response = ui
                        .group(|ui| {
                            ui.set_min_height(88.0);
                            ui.horizontal(|ui| {
                                ui.allocate_ui(egui::vec2(72.0, 72.0), |ui| {
                                    if let Some(icon) = app.icon.as_deref() {
                                        if let Some(texture) = self.load_icon(ctx, icon) {
                                            ui.add(
                                                egui::Image::new(&texture)
                                                    .fit_to_exact_size(egui::vec2(64.0, 64.0)),
                                            );
                                        } else {
                                            ui.add(egui::Spinner::new().size(24.0));
                                        }
                                    } else {
                                        ui.add(egui::Label::new(
                                            egui::RichText::new(
                                                app.name
                                                    .chars()
                                                    .next()
                                                    .unwrap_or('?')
                                                    .to_ascii_uppercase()
                                                    .to_string(),
                                            )
                                            .size(28.0)
                                            .strong(),
                                        ));
                                    }
                                });
                                ui.vertical(|ui| {
                                    ui.label(
                                        egui::RichText::new(&app.display_name).strong().size(17.0),
                                    );
                                    ui.label(&app.name);
                                    ui.colored_label(
                                        if app.installed {
                                            egui::Color32::from_rgb(80, 180, 120)
                                        } else {
                                            egui::Color32::GRAY
                                        },
                                        if app.installed {
                                            "Instalado"
                                        } else {
                                            "Disponivel"
                                        },
                                    );
                                    if !app.category.is_empty() {
                                        ui.label(app.category.as_str());
                                    }
                                    ui.add(egui::Label::new(app.description.as_str()).wrap());
                                });
                            });
                        })
                        .response;
                    if response.clicked() {
                        self.selected = index;
                    }
                    ui.add_space(4.0);
                }
            });

            if let Some(app) = self.merged_apps.get(self.selected).cloned() {
                egui::TopBottomPanel::bottom("actions").show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        if app.installed {
                            if ui
                                .add_enabled(!self.action_running, egui::Button::new("Remover"))
                                .clicked()
                            {
                                remove = Some(app.name);
                            }
                        } else {
                            let available = source_available(&app.source, &app.url);
                            let label = match app.source.as_str() {
                                "download" | "direct" | "store" => "Abrir",
                                "apt" if !available => "APT indisponivel",
                                "flatpak" if !available => "Flatpak indisponivel",
                                "snap" if !available => "Snap indisponivel",
                                _ => "Instalar",
                            };
                            if ui
                                .add_enabled(
                                    !self.action_running
                                        && (available
                                            || matches!(
                                                app.source.as_str(),
                                                "download" | "direct" | "store"
                                            )),
                                    egui::Button::new(label),
                                )
                                .clicked()
                            {
                                install = Some(app.name);
                            }
                        }
                    });
                });
            }
            if let Some(package) = install {
                self.run_action(package, true);
            }
            if let Some(package) = remove {
                self.run_action(package, false);
            }
        });
    }
}

fn unbase64(value: &str) -> Result<Vec<u8>, ()> {
    let alphabet = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = Vec::new();
    let bytes = value.as_bytes();
    for chunk in bytes.chunks(4) {
        let mut acc = [64u8; 4];
        for (i, byte) in chunk.iter().enumerate() {
            acc[i] = alphabet.iter().position(|b| b == byte).ok_or(())? as u8;
        }
        if acc[0] == 64 || acc[1] == 64 {
            return Err(());
        }
        out.push((acc[0] << 2) | (acc[1] >> 4));
        if acc[2] != 64 {
            out.push((acc[1] << 4 | acc[2] >> 2) as u8);
        }
        if acc[3] != 64 {
            out.push((acc[2] << 6 | acc[3]) as u8);
        }
    }
    Ok(out)
}

fn resolve_icon_url(icon: &str) -> String {
    if icon.starts_with("http://") || icon.starts_with("https://") {
        return icon.to_string();
    }
    if icon.starts_with('/') {
        format!(
            "https://raw.githubusercontent.com/agora-nao01/aptbutstore/main{}",
            icon
        )
    } else {
        format!("https://raw.githubusercontent.com/agora-nao01/aptbutstore/main/{icon}")
    }
}

fn fetch_store() -> Option<Vec<StoreApp>> {
    let branches = ["main", "master"];
    for branch in branches {
        let paths = [
            "store/index.json",
            "store/apps.json",
            "store/packages.json",
            "index.json",
            "apps.json",
            "packages.json",
        ];
        for name in paths {
            let url = format!(
                "https://raw.githubusercontent.com/agora-nao01/aptbutstore/{branch}/{name}"
            );
            if let Ok(response) = ureq::get(&url).call() {
                if let Ok(text) = response.into_string() {
                    if let Ok(mut apps) = parse_store_manifest(&text) {
                        for app in &mut apps {
                            app.icon = resolve_store_icon(app.icon.as_str());
                        }
                        return Some(apps);
                    }
                }
            }
        }
    }
    None
}

fn parse_store_manifest(text: &str) -> Result<Vec<StoreApp>, serde_json::Error> {
    if let Ok(apps) = serde_json::from_str::<Vec<StoreApp>>(text) {
        return Ok(apps);
    }
    #[derive(Deserialize)]
    struct Wrapper {
        #[serde(default)]
        apps: Vec<StoreApp>,
        #[serde(default)]
        packages: Vec<StoreApp>,
    }
    let wrapper = serde_json::from_str::<Wrapper>(text)?;
    if !wrapper.apps.is_empty() {
        Ok(wrapper.apps)
    } else {
        Ok(wrapper.packages)
    }
}

fn resolve_store_icon(icon: &str) -> String {
    if icon.is_empty() {
        String::new()
    } else {
        resolve_icon_url(icon)
    }
}

fn normalize_text(value: &str) -> String {
    value
        .chars()
        .flat_map(char::to_lowercase)
        .filter(|c| c.is_alphanumeric() || c.is_whitespace())
        .map(|c| match c {
            'á' | 'à' | 'ã' | 'â' | 'ä' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'í' | 'ì' | 'î' | 'ï' => 'i',
            'ó' | 'ò' | 'õ' | 'ô' | 'ö' => 'o',
            'ú' | 'ù' | 'û' | 'ü' => 'u',
            'ç' => 'c',
            other => other,
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn search_score(query: &str, searchable: &str, name: &str, display_name: &str) -> i32 {
    if searchable.contains(query) || name == query || display_name == query {
        let mut score = 100;
        if name == query {
            score += 300;
        } else if display_name == query {
            score += 250;
        } else if name.starts_with(query) || display_name.starts_with(query) {
            score += 150;
        }
        return score;
    }

    let terms = query.split_whitespace().collect::<Vec<_>>();
    if terms.is_empty() || !terms.iter().all(|term| searchable.contains(term)) {
        return 0;
    }
    50 + terms.len() as i32 * 10
}

fn is_installed(package: &str, source: &str) -> bool {
    match source {
        "flatpak" => Command::new("flatpak")
            .args(["info", package])
            .output()
            .is_ok_and(|output| output.status.success()),
        "snap" => Command::new("snap")
            .args(["list", package])
            .output()
            .is_ok_and(|output| output.status.success()),
        "apt" => {
            if !command_exists("dpkg-query") {
                return false;
            }
            Command::new("dpkg-query")
                .args(["-W", "-f=${db:Status-Abbrev}", package])
                .output()
                .ok()
                .and_then(|output| String::from_utf8(output.stdout).ok())
                .is_some_and(|status| status.starts_with("ii "))
        }
        _ => false,
    }
}

fn run_package_action(
    source: &str,
    package: &str,
    url: &str,
    install: bool,
) -> std::io::Result<std::process::Output> {
    if matches!(source, "download" | "direct" | "store") {
        if url.is_empty() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "Este aplicativo nao possui URL configurada",
            ));
        }
        return Command::new("xdg-open").arg(url).output();
    }
    let args: Vec<&str> = match source {
        "flatpak" => {
            if !command_exists("flatpak") {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    "Flatpak nao esta instalado neste sistema",
                ));
            }
            if install {
                vec!["flatpak", "install", "-y", "flathub", package]
            } else {
                vec!["flatpak", "uninstall", "-y", package]
            }
        }
        "snap" => {
            if !command_exists("snap") {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    "Snap nao esta instalado neste sistema",
                ));
            }
            if install {
                vec!["snap", "install", package]
            } else {
                vec!["snap", "remove", package]
            }
        }
        "apt" => {
            if !command_exists("apt-get") {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    "APT nao esta disponivel neste sistema",
                ));
            }
            if !command_exists("pkexec") {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    "pkexec nao esta disponivel para autorizacao",
                ));
            }
            if install {
                vec!["apt-get", "install", "-y", package]
            } else {
                vec!["apt-get", "remove", "-y", package]
            }
        }
        _ => {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!("Fonte de pacote desconhecida: {source}"),
            ))
        }
    };
    Command::new("pkexec")
        .args(args)
        .stdin(Stdio::null())
        .output()
}

fn command_exists(command: &str) -> bool {
    std::env::var_os("PATH")
        .unwrap_or_default()
        .to_string_lossy()
        .split(':')
        .any(|directory| std::path::Path::new(directory).join(command).is_file())
}

fn source_available(source: &str, url: &str) -> bool {
    match source {
        "flatpak" => command_exists("flatpak"),
        "snap" => command_exists("snap"),
        "apt" => command_exists("apt-get") && command_exists("pkexec"),
        "download" | "direct" | "store" => !url.is_empty(),
        _ => false,
    }
}

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1100.0, 720.0])
            .with_min_inner_size([820.0, 560.0])
            .with_title("APT but Store"),
        ..Default::default()
    };
    eframe::run_native(
        "APT but Store",
        options,
        Box::new(|cc| Ok(Box::new(AptStoreApp::new(cc)))),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_array_manifest() {
        let text = r#"[{"name":"firefox","display_name":"Firefox","icon":"icons/firefox.png"}]"#;
        let apps = parse_store_manifest(text).unwrap();
        assert_eq!(apps[0].name, "firefox");
        assert_eq!(apps[0].display_name, "Firefox");
    }

    #[test]
    fn parses_wrapped_manifest() {
        let text = r#"{"apps":[{"package":"neovim","description":"Editor"}]}"#;
        let apps = parse_store_manifest(text).unwrap();
        assert_eq!(apps[0].name, "neovim");
    }

    #[test]
    fn search_normalizes_accents_and_case() {
        assert_eq!(normalize_text("VÍdeo & Áudio"), "video audio");
    }

    #[test]
    fn search_matches_alias_terms_and_exact_names() {
        let query = normalize_text("vscode");
        let searchable = normalize_text("code visual studio code vscode");
        let score = search_score(
            &query,
            &searchable,
            &normalize_text("code"),
            &normalize_text("visual studio code"),
        );
        assert!(score > 0);
    }
}
