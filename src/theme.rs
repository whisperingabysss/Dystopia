use egui::Color32;
#[cfg(target_os = "linux")]
use serde::Deserialize;

#[derive(Debug, Clone)]
pub struct Theme {
    pub is_light: bool,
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
        Self::dark()
    }
}

impl Theme {
    pub fn dark() -> Self {
        let accent = hex("#ccbdff");
        Self {
            is_light: false,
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

    pub fn light() -> Self {
        let accent = hex("#6547d6");
        Self {
            is_light: true,
            bg_base: hex("#f4f3f8"),
            bg_elevated: hex("#ffffff"),
            bg_elevated2: hex("#eceaf4"),
            border: hex("#c9c4d6"),
            border_soft: hex("#dedae8"),
            text: hex("#171522"),
            text_muted: hex("#4c4660"),
            text_dim: hex("#6c6680"),
            accent,
            accent_text: hex("#ffffff"),
            accent_soft: hex("#e7e1ff"),
            dynamic_accent: accent,
        }
    }

    pub fn load(light: bool) -> Self {
        if light {
            return Self::light();
        }
        #[allow(unused_mut)]
        let mut t = Self::dark();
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

    pub fn adapt_accent(&self, dominant: Color32) -> Color32 {
        let blended = Self::blend(self.accent, dominant, 0.72);
        if !self.is_light {
            return blended;
        }
        // Keep dynamic accent saturated and readable on light frosted surfaces
        let luma = 0.299 * blended.r() as f32 + 0.587 * blended.g() as f32 + 0.114 * blended.b() as f32;
        if luma > 145.0 {
            Self::blend(blended, Color32::from_rgb(38, 28, 84), 0.42)
        } else {
            blended
        }
    }

    pub fn backdrop_base(&self) -> Color32 {
        if self.is_light {
            Color32::from_rgba_unmultiplied(245, 244, 250, 255)
        } else {
            Color32::from_rgba_unmultiplied(12, 11, 17, 232)
        }
    }

    pub fn backdrop_scrim(&self) -> Color32 {
        if self.is_light {
            Color32::from_rgba_unmultiplied(247, 246, 252, 186)
        } else {
            Color32::from_rgba_unmultiplied(10, 9, 14, 142)
        }
    }

    pub fn panel_fill(&self, mobile: bool) -> Color32 {
        if self.is_light {
            Color32::from_rgba_unmultiplied(255, 255, 255, if mobile { 206 } else { 216 })
        } else {
            Color32::from_rgba_unmultiplied(16, 15, 22, if mobile { 120 } else { 152 })
        }
    }

    pub fn dock_fill(&self) -> Color32 {
        if self.is_light {
            Color32::from_rgba_unmultiplied(255, 255, 255, 234)
        } else {
            Color32::from_rgba_unmultiplied(20, 19, 28, 215)
        }
    }

    pub fn modal_fill(&self) -> Color32 {
        if self.is_light {
            Color32::from_rgba_unmultiplied(252, 251, 255, 250)
        } else {
            Color32::from_rgba_unmultiplied(24, 22, 34, 248)
        }
    }

    pub fn pill_fill(&self, hovered: bool) -> Color32 {
        if self.is_light {
            Color32::from_rgba_unmultiplied(26, 23, 42, if hovered { 24 } else { 12 })
        } else {
            Color32::from_rgba_unmultiplied(255, 255, 255, if hovered { 22 } else { 11 })
        }
    }

    pub fn subtle_fill(&self) -> Color32 {
        if self.is_light {
            Color32::from_rgba_unmultiplied(26, 23, 42, 10)
        } else {
            Color32::from_rgba_unmultiplied(255, 255, 255, 9)
        }
    }

    pub fn card_stroke(&self) -> Color32 {
        if self.is_light {
            Color32::from_rgba_unmultiplied(24, 21, 38, 24)
        } else {
            Color32::from_rgba_unmultiplied(255, 255, 255, 16)
        }
    }

    pub fn strong_stroke(&self) -> Color32 {
        if self.is_light {
            Color32::from_rgba_unmultiplied(24, 21, 38, 38)
        } else {
            Color32::from_rgba_unmultiplied(255, 255, 255, 28)
        }
    }

    pub fn ink(&self) -> Color32 {
        if self.is_light {
            Color32::from_rgb(22, 20, 34)
        } else {
            Color32::WHITE
        }
    }

    pub fn ink_soft(&self) -> Color32 {
        if self.is_light {
            Color32::from_rgba_unmultiplied(30, 27, 44, 245)
        } else {
            Color32::from_rgba_unmultiplied(245, 243, 250, 245)
        }
    }

    pub fn scrubber_track(&self) -> Color32 {
        if self.is_light {
            Color32::from_rgba_unmultiplied(26, 23, 42, 34)
        } else {
            Color32::from_rgba_unmultiplied(255, 255, 255, 36)
        }
    }

    pub fn scrubber_fill(&self) -> Color32 {
        if self.is_light {
            Color32::from_rgba_unmultiplied(32, 28, 48, 230)
        } else {
            Color32::from_rgba_unmultiplied(245, 243, 255, 230)
        }
    }

    pub fn play_btn_bg(&self) -> Color32 {
        if self.is_light {
            Color32::from_rgb(24, 22, 36)
        } else {
            Color32::WHITE
        }
    }

    pub fn play_btn_fg(&self) -> Color32 {
        if self.is_light {
            Color32::WHITE
        } else {
            Color32::from_rgb(16, 15, 22)
        }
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
