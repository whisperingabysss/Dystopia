use egui::Color32;
#[cfg(target_os = "linux")]
use serde::Deserialize;

#[derive(Debug, Clone)]
pub struct Theme {
    pub bg_base: Color32,
    pub bg_elevated: Color32,
    pub bg_elevated2: Color32,
    pub border: Color32,
    pub border_soft: Color32,
    pub text: Color32,
    pub text_muted: Color32,
    pub text_dim: Color32,
    pub accent: Color32,
    pub accent_text: Color32,
    pub accent_soft: Color32,
    pub dynamic_accent: Color32,
}

#[cfg(target_os = "linux")]
#[derive(Deserialize)]
struct QuickshellColors {
    bg_base: Option<String>,
    bg_elevated: Option<String>,
    bg_elevated2: Option<String>,
    border: Option<String>,
    border_soft: Option<String>,
    text: Option<String>,
    text_muted: Option<String>,
    text_dim: Option<String>,
    accent: Option<String>,
    accent_text: Option<String>,
    accent_soft: Option<String>,
}

impl Default for Theme {
    fn default() -> Self {
        let accent = hex("#ccbdff");
        Self {
            bg_base: hex("#141318"),
            bg_elevated: hex("#201f24"),
            bg_elevated2: hex("#1c1b20"),
            border: hex("#938f99"),
            border_soft: hex("#48454e"),
            text: hex("#e6e1e9"),
            text_muted: hex("#cac3dc"),
            text_dim: hex("#cac4cf"),
            accent,
            accent_text: hex("#33275e"),
            accent_soft: hex("#4a3e76"),
            dynamic_accent: accent,
        }
    }
}

impl Theme {
    pub fn load() -> Self {
        let mut t = Self::default();
        #[cfg(target_os = "linux")]
        if let Some(cfg) = dirs::config_dir() {
            let path = cfg.join("quickshell/colors.json");
            if let Ok(raw) = std::fs::read_to_string(path) {
                if let Ok(c) = serde_json::from_str::<QuickshellColors>(&raw) {
                    if let Some(v) = c.bg_base { t.bg_base = hex(&v); }
                    if let Some(v) = c.bg_elevated { t.bg_elevated = hex(&v); }
                    if let Some(v) = c.bg_elevated2 { t.bg_elevated2 = hex(&v); }
                    if let Some(v) = c.border { t.border = hex(&v); }
                    if let Some(v) = c.border_soft { t.border_soft = hex(&v); }
                    if let Some(v) = c.text { t.text = hex(&v); }
                    if let Some(v) = c.text_muted { t.text_muted = hex(&v); }
                    if let Some(v) = c.text_dim { t.text_dim = hex(&v); }
                    if let Some(v) = c.accent {
                        t.accent = hex(&v);
                        t.dynamic_accent = t.accent;
                    }
                    if let Some(v) = c.accent_text { t.accent_text = hex(&v); }
                    if let Some(v) = c.accent_soft { t.accent_soft = hex(&v); }
                }
            }
        }
        t
    }

    pub fn with_alpha(c: Color32, alpha: u8) -> Color32 {
        Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), alpha)
    }

    pub fn blend(a: Color32, b: Color32, t: f32) -> Color32 {
        let t = t.clamp(0.0, 1.0);
        let inv = 1.0 - t;
        Color32::from_rgb(
            (a.r() as f32 * inv + b.r() as f32 * t) as u8,
            (a.g() as f32 * inv + b.g() as f32 * t) as u8,
            (a.b() as f32 * inv + b.b() as f32 * t) as u8,
        )
    }
}

pub fn hex(s: &str) -> Color32 {
    let s = s.trim().trim_start_matches('#');
    if s.len() >= 6 {
        let r = u8::from_str_radix(&s[0..2], 16).unwrap_or(20);
        let g = u8::from_str_radix(&s[2..4], 16).unwrap_or(19);
        let b = u8::from_str_radix(&s[4..6], 16).unwrap_or(24);
        Color32::from_rgb(r, g, b)
    } else {
        Color32::from_rgb(20, 19, 24)
    }
}
