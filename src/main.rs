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
}

#[derive(Clone, Debug, Default)]
struct PackageApp {
    name: String,
    display_name: String,
    description: String,
    category: String,
    installed: bool,
    icon: Option<String>,
}

#[derive(Clone, Debug)]
enum BackgroundMessage {
    Store(Vec<StoreApp>),
    Packages(Vec<PackageApp>),
    Action(String),
}

struct AptStoreApp {
    query: String,
    packages: Vec<PackageApp>,
    store_apps: Vec<StoreApp>,
    merged_apps: Vec<PackageApp>,
    selected: usize,
    receiver: Receiver<BackgroundMessage>,
    sender: Sender<BackgroundMessage>,
    action_running: bool,
    status: String,
    textures: HashMap<String, egui::TextureHandle>,
}

impl AptStoreApp {
    fn new(_cc: &eframe::CreationContext<'_>) -> Self {
        let (sender, receiver) = mpsc::channel();
        let store_sender = sender.clone();
        thread::spawn(move || {
            if let Some(apps) = fetch_store() {
                let _ = store_sender.send(BackgroundMessage::Store(apps));
            }
        });
        let package_sender = sender.clone();
        thread::spawn(move || {
            let _ = package_sender.send(BackgroundMessage::Packages(load_apt_packages()));
        });

        Self {
            query: String::new(),
            packages: Vec::new(),
            store_apps: Vec::new(),
            merged_apps: Vec::new(),
            selected: 0,
            receiver,
            sender,
            action_running: false,
            status: "Carregando catalogo APT...".into(),
            textures: HashMap::new(),
        }
    }

    fn refresh_list(&mut self) {
        let q = self.query.trim().to_lowercase();
        let mut results = if q.is_empty() {
            self.packages.clone()
        } else {
            self.packages
                .iter()
                .filter(|p| {
                    p.name.to_lowercase().contains(&q)
                        || p.display_name.to_lowercase().contains(&q)
                        || p.description.to_lowercase().contains(&q)
                })
                .cloned()
                .collect::<Vec<_>>()
        };

        for store in &self.store_apps {
            if let Some(package) = results.iter_mut().find(|p| p.name == store.name) {
                if !store.display_name.is_empty() {
                    package.display_name = store.display_name.clone();
                }
                if !store.description.is_empty() {
                    package.description = store.description.clone();
                }
                if !store.category.is_empty() {
                    package.category = store.category.clone();
                }
                package.icon = (!store.icon.is_empty()).then(|| resolve_icon_url(&store.icon));
            } else if q.is_empty()
                || store.name.to_lowercase().contains(&q)
                || store.display_name.to_lowercase().contains(&q)
            {
                results.push(PackageApp {
                    name: store.name.clone(),
                    display_name: if store.display_name.is_empty() {
                        store.name.clone()
                    } else {
                        store.display_name.clone()
                    },
                    description: store.description.clone(),
                    category: store.category.clone(),
                    installed: is_installed(&store.name),
                    icon: (!store.icon.is_empty()).then(|| resolve_icon_url(&store.icon)),
                });
            }
        }
        results.truncate(200);
        self.merged_apps = results;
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
        thread::spawn(move || {
            let args = if install {
                vec!["apt-get", "install", "-y", &package]
            } else {
                vec!["apt-get", "remove", "-y", &package]
            };
            let result = Command::new("pkexec")
                .args(args)
                .stdin(Stdio::null())
                .output();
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
                BackgroundMessage::Packages(packages) => {
                    self.packages = packages;
                    self.status = format!("{} pacotes APT disponiveis", self.packages.len());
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
                        let _ = sender.send(BackgroundMessage::Packages(load_apt_packages()));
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
                    "Sistema",
                    "Utilidades",
                ] {
                    if ui.selectable_label(category == "Todos", category).clicked() {
                        if category == "Todos" {
                            self.query.clear();
                        } else {
                            self.query = category.to_lowercase();
                        }
                        self.refresh_list();
                    }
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
                            let _ = sender.send(BackgroundMessage::Packages(load_apt_packages()));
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
                        } else if ui
                            .add_enabled(!self.action_running, egui::Button::new("Instalar"))
                            .clicked()
                        {
                            install = Some(app.name);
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

fn load_apt_packages() -> Vec<PackageApp> {
    let output = Command::new("apt-cache")
        .args(["search", "."])
        .stdout(Stdio::piped())
        .output();
    let mut packages = Vec::new();
    let Ok(output) = output else { return packages };
    for line in String::from_utf8_lossy(&output.stdout).lines().take(500) {
        let Some((name, description)) = line.split_once(" - ") else {
            continue;
        };
        let name = name.trim();
        if name.is_empty() {
            continue;
        }
        packages.push(PackageApp {
            display_name: name.replace('-', " "),
            name: name.to_string(),
            description: description.to_string(),
            category: guess_category(name, description),
            installed: is_installed(name),
            icon: find_icon(name),
        });
    }
    packages.sort_by(|a, b| a.name.cmp(&b.name));
    packages
}

fn is_installed(package: &str) -> bool {
    Command::new("dpkg-query")
        .args(["-W", "-f=${db:Status-Abbrev}", package])
        .output()
        .ok()
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .is_some_and(|status| status.starts_with("ii "))
}

fn guess_category(name: &str, description: &str) -> String {
    let text = format!("{} {}", name, description).to_lowercase();
    if text.contains("game") || text.contains("jogo") {
        "Jogos".into()
    } else if text.contains("browser")
        || text.contains("mail")
        || text.contains("network")
        || text.contains("internet")
    {
        "Internet".into()
    } else if text.contains("image")
        || text.contains("video")
        || text.contains("audio")
        || text.contains("music")
    {
        "Midia".into()
    } else if text.contains("compiler") || text.contains("developer") || text.contains("library") {
        "Desenvolvimento".into()
    } else if text.contains("system") || text.contains("kernel") || text.contains("daemon") {
        "Sistema".into()
    } else {
        "Utilidades".into()
    }
}

fn find_icon(package: &str) -> Option<String> {
    let bases = [
        "/usr/share/icons/hicolor/128x128/apps",
        "/usr/share/icons/hicolor/64x64/apps",
        "/usr/share/pixmaps",
        "/usr/share/app-info/icons",
    ];
    for base in bases {
        for extension in ["png", "svg"] {
            let candidate = format!("{base}/{package}.{extension}");
            if std::path::Path::new(&candidate).exists() {
                return Some(candidate);
            }
        }
    }
    None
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
}
