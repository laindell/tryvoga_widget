//! Unified aerial threat classification registry (`ThreatCategoryRegistry`).
//!
//! Guarantees:
//! - Every confirmed threat type maps to a single canonical [`ThreatCategoryId`].
//! - Only exact normalized alias matches are accepted — no substring guessing.
//! - Missing, generic, or ambiguous inputs (`"бпла"`, `"ракета"`, `"air_raid"`, bare
//!   `"іскандер"`, etc.) always map to [`ThreatCategoryId::Unknown`].
//! - Providers that do not supply confirmed target categories (e.g. `ubilling`,
//!   `neptun`, `alerts_in_ua` administrative feeds) are marked `supports_categories: false`
//!   so categories are never artificially simulated.

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use crate::theme_sync::Rgba;

// ============================================================================
// Canonical IDs, vector icon keys, and UI color palette
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ThreatCategoryId {
    Shahed,
    JetShahed,
    Banderol,
    FpvDrone,
    ReconUav,
    Aviation,
    CruiseMissile,
    Ballistic,
    HighSpeedTarget,
    Kab,
    Unknown,
}

impl ThreatCategoryId {
    pub const ALL: [ThreatCategoryId; 11] = [
        Self::Shahed,
        Self::JetShahed,
        Self::Banderol,
        Self::FpvDrone,
        Self::ReconUav,
        Self::Aviation,
        Self::CruiseMissile,
        Self::Ballistic,
        Self::HighSpeedTarget,
        Self::Kab,
        Self::Unknown,
    ];

    pub const fn id(self) -> &'static str {
        match self {
            Self::Shahed => "shahed",
            Self::JetShahed => "jet_shahed",
            Self::Banderol => "banderol",
            Self::FpvDrone => "fpv_drone",
            Self::ReconUav => "recon_uav",
            Self::Aviation => "aviation",
            Self::CruiseMissile => "cruise_missile",
            Self::Ballistic => "ballistic",
            Self::HighSpeedTarget => "high_speed_target",
            Self::Kab => "kab",
            Self::Unknown => "unknown",
        }
    }

    pub fn from_canonical_id(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "shahed" => Some(Self::Shahed),
            "jet_shahed" => Some(Self::JetShahed),
            "banderol" => Some(Self::Banderol),
            "fpv_drone" => Some(Self::FpvDrone),
            "recon_uav" => Some(Self::ReconUav),
            "aviation" => Some(Self::Aviation),
            "cruise_missile" => Some(Self::CruiseMissile),
            "ballistic" => Some(Self::Ballistic),
            "high_speed_target" => Some(Self::HighSpeedTarget),
            "kab" => Some(Self::Kab),
            "unknown" => Some(Self::Unknown),
            _ => None,
        }
    }

    pub fn is_known(self) -> bool {
        self != Self::Unknown
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ThreatIcon {
    DeltaDrone,
    JetDrone,
    MiniCruise,
    QuadFpv,
    ReconWing,
    Aircraft,
    CruiseMissile,
    BallisticArc,
    HighSpeedChevron,
    GuidedBomb,
    UnknownRadar,
}

impl ThreatIcon {
    pub const fn key(self) -> &'static str {
        match self {
            Self::DeltaDrone => "delta_drone",
            Self::JetDrone => "jet_drone",
            Self::MiniCruise => "mini_cruise",
            Self::QuadFpv => "quad_fpv",
            Self::ReconWing => "recon_wing",
            Self::Aircraft => "aircraft",
            Self::CruiseMissile => "cruise_missile",
            Self::BallisticArc => "ballistic_arc",
            Self::HighSpeedChevron => "high_speed_chevron",
            Self::GuidedBomb => "guided_bomb",
            Self::UnknownRadar => "unknown_radar",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThreatColorSpec {
    pub dark_fg_hex: u32,
    pub light_fg_hex: u32,
    pub dark_bg_hex: u32,
    pub light_bg_hex: u32,
}

impl ThreatColorSpec {
    pub fn fg(&self, is_light: bool) -> Rgba {
        Rgba::hex(if is_light { self.light_fg_hex } else { self.dark_fg_hex }, 1.0)
    }

    pub fn bg(&self, is_light: bool) -> Rgba {
        Rgba::hex(if is_light { self.light_bg_hex } else { self.dark_bg_hex }, if is_light { 0.92 } else { 0.88 })
    }
}

#[derive(Debug, Clone)]
pub struct ThreatCategorySpec {
    pub id: ThreatCategoryId,
    pub code: &'static str,
    pub name_uk: &'static str,
    pub name_en: &'static str,
    pub short_uk: &'static str,
    pub short_en: &'static str,
    pub icon: ThreatIcon,
    pub colors: ThreatColorSpec,
    pub aliases: &'static [&'static str],
}

impl ThreatCategorySpec {
    pub fn display_name(&self, en: bool) -> &'static str {
        if en { self.name_en } else { self.name_uk }
    }

    pub fn display_short(&self, en: bool) -> &'static str {
        if en { self.short_en } else { self.short_uk }
    }
}

const THREAT_SPECS: &[ThreatCategorySpec] = &[
    ThreatCategorySpec {
        id: ThreatCategoryId::Shahed,
        code: "shahed",
        name_uk: "Шахед",
        name_en: "Shahed",
        short_uk: "Шахед",
        short_en: "Shahed",
        icon: ThreatIcon::DeltaDrone,
        colors: ThreatColorSpec {
            dark_fg_hex: 0xf59e0b,
            light_fg_hex: 0xb45309,
            dark_bg_hex: 0x3b2a10,
            light_bg_hex: 0xfef3c7,
        },
        aliases: &[
            "shahed",
            "шахед",
            "шахеди",
            "шахід",
            "shahed-136",
            "shahed 136",
            "shahed136",
            "shahed-131",
            "shahed 131",
            "shahed131",
            "geran-2",
            "geran 2",
            "герань-2",
            "герань 2",
            "герань",
            "ударний бпла типу shahed",
            "ударний дрон типу shahed",
            "бпла типу shahed",
            "дрон типу shahed",
            "бпла типу шахед",
            "шахед-136",
            "шахед-131",
            "mohed",
            "мопед",
        ],
    },
    ThreatCategorySpec {
        id: ThreatCategoryId::JetShahed,
        code: "jet_shahed",
        name_uk: "Реактивний шахед",
        name_en: "Jet Shahed",
        short_uk: "Реакт. шахед",
        short_en: "Jet Shahed",
        icon: ThreatIcon::JetDrone,
        colors: ThreatColorSpec {
            dark_fg_hex: 0xf97316,
            light_fg_hex: 0xc2410c,
            dark_bg_hex: 0x3f210e,
            light_bg_hex: 0xffedd5,
        },
        aliases: &[
            "jet_shahed",
            "jet shahed",
            "jet-shahed",
            "реактивний шахед",
            "реактивні шахеди",
            "реактивний shahed",
            "shahed-238",
            "shahed 238",
            "shahed238",
            "шахед-238",
            "шахед 238",
            "geran-3",
            "geran 3",
            "герань-3",
            "герань 3",
            "реактивна герань",
            "реактивний дрон типу shahed",
            "реактивний бпла типу shahed",
        ],
    },
    ThreatCategorySpec {
        id: ThreatCategoryId::Banderol,
        code: "banderol",
        name_uk: "Бандероль",
        name_en: "Banderol",
        short_uk: "Бандероль",
        short_en: "Banderol",
        icon: ThreatIcon::MiniCruise,
        colors: ThreatColorSpec {
            dark_fg_hex: 0xeab308,
            light_fg_hex: 0xa16207,
            dark_bg_hex: 0x382f0c,
            light_bg_hex: 0xfef9c3,
        },
        aliases: &[
            "banderol",
            "бандероль",
            "s8000",
            "s-8000",
            "s8000 banderol",
            "s8000 бандероль",
            "с8000",
            "с-8000",
            "бпла бандероль",
            "дрон бандероль",
            "ракета бандероль",
        ],
    },
    ThreatCategorySpec {
        id: ThreatCategoryId::FpvDrone,
        code: "fpv_drone",
        name_uk: "FPV-дрон",
        name_en: "FPV Drone",
        short_uk: "FPV",
        short_en: "FPV",
        icon: ThreatIcon::QuadFpv,
        colors: ThreatColorSpec {
            dark_fg_hex: 0x2dd4bf,
            light_fg_hex: 0x0f766e,
            dark_bg_hex: 0x103330,
            light_bg_hex: 0xccfbf1,
        },
        aliases: &[
            "fpv_drone",
            "fpv-drone",
            "fpv drone",
            "fpv",
            "fpv-дрон",
            "fpv дрон",
            "fpv-дрони",
            "fpv дрони",
            "фпв",
            "фпв-дрон",
            "фпв дрон",
            "фпв-дрони",
            "фпв дрони",
            "fpv-бпла",
            "фпв бпла",
        ],
    },
    ThreatCategorySpec {
        id: ThreatCategoryId::ReconUav,
        code: "recon_uav",
        name_uk: "Розвідник",
        name_en: "Recon UAV",
        short_uk: "Розвідник",
        short_en: "Recon",
        icon: ThreatIcon::ReconWing,
        colors: ThreatColorSpec {
            dark_fg_hex: 0x38bdf8,
            light_fg_hex: 0x0369a1,
            dark_bg_hex: 0x102d3f,
            light_bg_hex: 0xe0f2fe,
        },
        aliases: &[
            "recon_uav",
            "recon uav",
            "recon-uav",
            "recon",
            "reconnaissance drone",
            "reconnaissance uav",
            "розвідник",
            "розвідувальний бпла",
            "розвідувальний дрон",
            "бпла-розвідник",
            "бпла розвідник",
            "дрон-розвідник",
            "дрон розвідник",
            "орлан",
            "орлан-10",
            "орлан-30",
            "orlan",
            "orlan-10",
            "orlan-30",
            "zala",
            "зала",
            "supercam",
            "суперкам",
            "суперкам-s350",
            "форпост",
            "forpost",
        ],
    },
    ThreatCategorySpec {
        id: ThreatCategoryId::Aviation,
        code: "aviation",
        name_uk: "Авіація",
        name_en: "Aviation",
        short_uk: "Авіація",
        short_en: "Aviation",
        icon: ThreatIcon::Aircraft,
        colors: ThreatColorSpec {
            dark_fg_hex: 0x818cf8,
            light_fg_hex: 0x4338ca,
            dark_bg_hex: 0x1e2242,
            light_bg_hex: 0xe0e7ff,
        },
        aliases: &[
            "aviation",
            "aircraft",
            "авіація",
            "ворожа авіація",
            "тактична авіація",
            "стратегічна авіація",
            "tactical aviation",
            "strategic aviation",
            "міг-31к",
            "міг-31",
            "mig-31k",
            "mig-31",
            "миг-31к",
            "ту-95",
            "ту-95мс",
            "tu-95",
            "tu-95ms",
            "ту-22м3",
            "tu-22m3",
            "ту-160",
            "tu-160",
            "су-34",
            "su-34",
            "су-35",
            "su-35",
            "су-57",
            "su-57",
            "а-50",
            "a-50",
            "a50",
            "літак",
            "зліт міг-31к",
        ],
    },
    ThreatCategorySpec {
        id: ThreatCategoryId::CruiseMissile,
        code: "cruise_missile",
        name_uk: "Крилата ракета",
        name_en: "Cruise Missile",
        short_uk: "Крил. ракета",
        short_en: "Cruise",
        icon: ThreatIcon::CruiseMissile,
        colors: ThreatColorSpec {
            dark_fg_hex: 0xef4444,
            light_fg_hex: 0xb91c1c,
            dark_bg_hex: 0x3d1717,
            light_bg_hex: 0xfee2e2,
        },
        aliases: &[
            "cruise_missile",
            "cruise missile",
            "cruise-missile",
            "cruise",
            "крилата ракета",
            "крилаті ракети",
            "кр",
            "калібр",
            "калибр",
            "kalibr",
            "caliber",
            // Cyrillic Х-series
            "х-101",
            "х-55",
            "х-555",
            "х-59",
            "х-69",
            "х-22",
            "х-32",
            "х-35",
            // Latin X / Kh series
            "x-101",
            "x-55",
            "x-555",
            "x-59",
            "x-69",
            "x-22",
            "x-32",
            "x-35",
            "kh-101",
            "kh-55",
            "kh-555",
            "kh-59",
            "kh-69",
            "kh-22",
            "kh-32",
            "kh-35",
            "іскандер-к",
            "искандер-к",
            "iskander-k",
            "р-500",
            "p-500",
            "оникс",
            "онікс",
            "onyx",
        ],
    },
    ThreatCategorySpec {
        id: ThreatCategoryId::Ballistic,
        code: "ballistic",
        name_uk: "Балістика",
        name_en: "Ballistic Missile",
        short_uk: "Балістика",
        short_en: "Ballistic",
        icon: ThreatIcon::BallisticArc,
        colors: ThreatColorSpec {
            dark_fg_hex: 0xf43f5e,
            light_fg_hex: 0x9f1239,
            dark_bg_hex: 0x3e1520,
            light_bg_hex: 0xffe4e6,
        },
        aliases: &[
            "ballistic",
            "ballistic_missile",
            "ballistic missile",
            "ballistic-missile",
            "балістика",
            "балістична ракета",
            "балістичні ракети",
            "загроза балістики",
            "іскандер-м",
            "искандер-м",
            "iskander-m",
            "kn-23",
            "kn23",
            "кн-23",
            "кинджал",
            "кинжал",
            "kinzhal",
            // Cyrillic Х / Latin X / Kh for Kh-47M2
            "х-47м2",
            "х-47",
            "x-47m2",
            "kh-47m2",
            "kh-47",
            "циркон",
            "zircon",
            "3м22",
            "3m22",
            // Cyrillic С / Latin S for S-300 / S-400
            "с-300",
            "с-400",
            "s-300",
            "s-400",
            "с300",
            "с400",
            "s300",
            "s400",
            "аеробалістика",
            "аеробалістична ракета",
            "aeroballistic",
        ],
    },
    ThreatCategorySpec {
        id: ThreatCategoryId::HighSpeedTarget,
        code: "high_speed_target",
        name_uk: "Швидкісна ціль",
        name_en: "High-Speed Target",
        short_uk: "Швидкісна",
        short_en: "High-Speed",
        icon: ThreatIcon::HighSpeedChevron,
        colors: ThreatColorSpec {
            dark_fg_hex: 0xe879f9,
            light_fg_hex: 0xa21caf,
            dark_bg_hex: 0x391940,
            light_bg_hex: 0xfae8ff,
        },
        aliases: &[
            "high_speed_target",
            "high-speed target",
            "high speed target",
            "high_speed",
            "high-speed",
            "high speed",
            "швидкісна ціль",
            "швидкісна",
            "швидкісні цілі",
            "швидка ціль",
            "fast target",
            "fast_target",
            "швидкісний об'єкт",
        ],
    },
    ThreatCategorySpec {
        id: ThreatCategoryId::Kab,
        code: "kab",
        name_uk: "КАБ",
        name_en: "Guided Bomb (KAB)",
        short_uk: "КАБ",
        short_en: "KAB",
        icon: ThreatIcon::GuidedBomb,
        colors: ThreatColorSpec {
            dark_fg_hex: 0xa78bfa,
            light_fg_hex: 0x6d28d9,
            dark_bg_hex: 0x2a1f45,
            light_bg_hex: 0xede9fe,
        },
        aliases: &[
            "kab",
            "каб",
            "каби",
            "керована авіабомба",
            "керовані авіабомби",
            "авіабомба",
            "guided_bomb",
            "guided bomb",
            "guided-bomb",
            "glide bomb",
            "умпк",
            "umpk",
            "фаб-250",
            "фаб-500",
            "фаб-1500",
            "фаб-3000",
            "fab-250",
            "fab-500",
            "fab-1500",
            "fab-3000",
            "уаб",
            "uab",
            "пуск каб",
            "пуски каб",
        ],
    },
    ThreatCategorySpec {
        id: ThreatCategoryId::Unknown,
        code: "unknown",
        name_uk: "Невідома ціль",
        name_en: "Unknown Target",
        short_uk: "Невідома",
        short_en: "Unknown",
        icon: ThreatIcon::UnknownRadar,
        colors: ThreatColorSpec {
            dark_fg_hex: 0x94a3b8,
            light_fg_hex: 0x475569,
            dark_bg_hex: 0x252a33,
            light_bg_hex: 0xe2e8f0,
        },
        aliases: &[
            "unknown",
            "unknown_target",
            "unknown target",
            "unidentified",
            "other",
            "невідома ціль",
            "невідома",
            "невідомий тип",
            "невстановлена ціль",
            "неідентифікована ціль",
        ],
    },
];

// ============================================================================
// Normalization (exact alias lookup, never substring guessing)
// ============================================================================

pub fn normalize_alias(raw: &str) -> String {
    let trimmed = raw.trim().trim_matches(|c: char| {
        matches!(
            c,
            '"' | '\'' | '«' | '»' | '.' | ',' | '!' | ';' | ':' | '(' | ')'
        )
    });
    if trimmed.is_empty() {
        return String::new();
    }

    let mut mapped = String::with_capacity(trimmed.len());
    for ch in trimmed.chars() {
        let norm = match ch {
            '–' | '—' | '−' | '‑' => '-',
            '’' | 'ʼ' | '`' | '‘' => '\'',
            _ => ch,
        };
        for lc in norm.to_lowercase() {
            mapped.push(lc);
        }
    }

    // Collapse consecutive whitespace into single space
    let collapsed = mapped.split_whitespace().collect::<Vec<_>>().join(" ");

    // Normalize spaces around hyphens: "х - 101" -> "х-101"
    let mut out = String::with_capacity(collapsed.len());
    let chars: Vec<char> = collapsed.chars().collect();
    for (i, &c) in chars.iter().enumerate() {
        if c == ' ' {
            let prev_hyphen = out.ends_with('-');
            let next_hyphen = chars.get(i + 1) == Some(&'-');
            if prev_hyphen || next_hyphen {
                continue;
            }
        }
        out.push(c);
    }
    out
}

// ============================================================================
// Provider capability registry
// ============================================================================

#[derive(Debug, Clone)]
pub struct ProviderThreatCapabilities {
    pub provider_id: String,
    pub supports_categories: bool,
    pub supported: HashSet<ThreatCategoryId>,
    pub custom_aliases: HashMap<String, ThreatCategoryId>,
}

impl ProviderThreatCapabilities {
    pub fn unsupported(provider_id: impl Into<String>) -> Self {
        Self {
            provider_id: provider_id.into(),
            supports_categories: false,
            supported: HashSet::new(),
            custom_aliases: HashMap::new(),
        }
    }

    pub fn with_categories(
        provider_id: impl Into<String>,
        categories: impl IntoIterator<Item = ThreatCategoryId>,
    ) -> Self {
        let mut supported: HashSet<ThreatCategoryId> = categories.into_iter().collect();
        supported.insert(ThreatCategoryId::Unknown);
        Self {
            provider_id: provider_id.into(),
            supports_categories: true,
            supported,
            custom_aliases: HashMap::new(),
        }
    }

    pub fn with_custom_alias(
        mut self,
        alias: &str,
        category: ThreatCategoryId,
    ) -> Self {
        let norm = normalize_alias(alias);
        if !norm.is_empty() {
            self.custom_aliases.insert(norm, category);
            self.supported.insert(category);
        }
        self
    }
}

pub struct ThreatCategoryRegistry {
    specs: HashMap<ThreatCategoryId, &'static ThreatCategorySpec>,
    by_code: HashMap<&'static str, ThreatCategoryId>,
    aliases: HashMap<String, ThreatCategoryId>,
    providers: HashMap<String, ProviderThreatCapabilities>,
}

impl Default for ThreatCategoryRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl ThreatCategoryRegistry {
    pub fn new() -> Self {
        let mut specs = HashMap::with_capacity(THREAT_SPECS.len());
        let mut by_code = HashMap::with_capacity(THREAT_SPECS.len());
        let mut aliases = HashMap::new();

        for spec in THREAT_SPECS {
            specs.insert(spec.id, spec);
            by_code.insert(spec.code, spec.id);
            let norm_id = normalize_alias(spec.code);
            aliases.insert(norm_id, spec.id);
            aliases.insert(normalize_alias(spec.name_uk), spec.id);
            aliases.insert(normalize_alias(spec.name_en), spec.id);
            for &alias in spec.aliases {
                let norm = normalize_alias(alias);
                if !norm.is_empty() {
                    aliases.insert(norm, spec.id);
                }
            }
        }

        let mut reg = Self {
            specs,
            by_code,
            aliases,
            providers: HashMap::new(),
        };

        // Administrative-only providers do NOT publish confirmed aerial target categories.
        // Register them explicitly as unsupported so categories are never artificially simulated.
        reg.register_provider_capabilities(ProviderThreatCapabilities::unsupported("ubilling"));
        reg.register_provider_capabilities(ProviderThreatCapabilities::unsupported("neptun"));
        reg.register_provider_capabilities(ProviderThreatCapabilities::unsupported("alerts_in_ua"));
        reg
    }

    pub fn global() -> &'static Self {
        static REGISTRY: OnceLock<ThreatCategoryRegistry> = OnceLock::new();
        REGISTRY.get_or_init(Self::new)
    }

    pub fn all(&self) -> &'static [ThreatCategorySpec] {
        THREAT_SPECS
    }

    pub fn get(&self, id: ThreatCategoryId) -> &'static ThreatCategorySpec {
        self.specs
            .get(&id)
            .copied()
            .unwrap_or_else(|| self.specs[&ThreatCategoryId::Unknown])
    }

    pub fn get_by_code(&self, code: &str) -> Option<&'static ThreatCategorySpec> {
        let norm = normalize_alias(code);
        let id = self.by_code.get(norm.as_str()).copied()?;
        self.specs.get(&id).copied()
    }

    pub fn register_provider_capabilities(&mut self, caps: ProviderThreatCapabilities) {
        let key = caps.provider_id.trim().to_ascii_lowercase();
        self.providers.insert(key, caps);
    }

    pub fn provider_capabilities(&self, provider_id: &str) -> Option<&ProviderThreatCapabilities> {
        let key = provider_id.trim().to_ascii_lowercase();
        self.providers.get(&key)
    }

    pub fn provider_supports_category(&self, provider_id: &str, cat: ThreatCategoryId) -> bool {
        let Some(caps) = self.provider_capabilities(provider_id) else {
            return true;
        };
        if !caps.supports_categories {
            return false;
        }
        caps.supported.contains(&cat)
    }

    pub fn supported_categories(&self, provider_id: &str) -> Vec<ThreatCategoryId> {
        let Some(caps) = self.provider_capabilities(provider_id) else {
            return ThreatCategoryId::ALL.to_vec();
        };
        if !caps.supports_categories {
            return Vec::new();
        }
        let mut out: Vec<ThreatCategoryId> = caps.supported.iter().copied().collect();
        out.sort();
        out
    }

    /// Strict exact normalized alias lookup. Never guesses by substring.
    /// Missing, generic, or ambiguous labels always return [`ThreatCategoryId::Unknown`].
    pub fn classify(&self, raw: Option<&str>) -> ThreatCategoryId {
        let Some(text) = raw else {
            return ThreatCategoryId::Unknown;
        };
        let norm = normalize_alias(text);
        if norm.is_empty() {
            return ThreatCategoryId::Unknown;
        }
        self.aliases
            .get(&norm)
            .copied()
            .unwrap_or(ThreatCategoryId::Unknown)
    }

    /// Provider-aware classification.
    /// - If provider has `supports_categories == false`, ALWAYS returns `Unknown`.
    /// - If provider is registered with a capability subset, checks `custom_aliases` first,
    ///   then `classify(raw)`, returning `Unknown` if that category is unsupported.
    /// - For unregistered local/generic providers, falls back to `classify(raw)`.
    pub fn classify_for_provider(&self, provider_id: &str, raw: Option<&str>) -> ThreatCategoryId {
        let Some(caps) = self.provider_capabilities(provider_id) else {
            return self.classify(raw);
        };
        if !caps.supports_categories {
            return ThreatCategoryId::Unknown;
        }
        let Some(text) = raw else {
            return ThreatCategoryId::Unknown;
        };
        let norm = normalize_alias(text);
        if norm.is_empty() {
            return ThreatCategoryId::Unknown;
        }
        let resolved = caps
            .custom_aliases
            .get(&norm)
            .copied()
            .unwrap_or_else(|| self.aliases.get(&norm).copied().unwrap_or(ThreatCategoryId::Unknown));
        if caps.supported.contains(&resolved) {
            resolved
        } else {
            ThreatCategoryId::Unknown
        }
    }
}

// ============================================================================
// Offline unit tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::d2d::{D2dContext, LayeredSurface};
    use crate::map_renderer::AdminLevel;
    use crate::provider::{
        FetchOptions, LocalJsonProvider, TerritoryAlertState, verify_provider_contract,
    };
    use crate::provider_manager::reconcile_responses;

    fn rgb_key(c: Rgba) -> (u8, u8, u8) {
        (
            (c.r * 255.0).round() as u8,
            (c.g * 255.0).round() as u8,
            (c.b * 255.0).round() as u8,
        )
    }

    #[test]
    fn test_registry_has_all_11_categories_with_unique_ids_names_icons_and_colors() {
        let reg = ThreatCategoryRegistry::global();
        assert_eq!(reg.all().len(), 11);
        assert_eq!(ThreatCategoryId::ALL.len(), 11);

        let mut ids = HashSet::new();
        let mut codes = HashSet::new();
        let mut uk_names = HashSet::new();
        let mut en_names = HashSet::new();
        let mut icons = HashSet::new();
        let mut dark_fg = HashSet::new();
        let mut light_fg = HashSet::new();

        for spec in reg.all() {
            assert!(ids.insert(spec.id), "duplicate id {:?}", spec.id);
            assert!(codes.insert(spec.code), "duplicate code {}", spec.code);
            assert!(uk_names.insert(spec.name_uk), "duplicate name_uk {}", spec.name_uk);
            assert!(en_names.insert(spec.name_en), "duplicate name_en {}", spec.name_en);
            assert!(icons.insert(spec.icon.key()), "duplicate icon {}", spec.icon.key());
            assert!(
                dark_fg.insert(rgb_key(spec.colors.fg(false))),
                "duplicate dark fg for {:?}",
                spec.id
            );
            assert!(
                light_fg.insert(rgb_key(spec.colors.fg(true))),
                "duplicate light fg for {:?}",
                spec.id
            );
            assert_eq!(ThreatCategoryId::from_canonical_id(spec.id.id()), Some(spec.id));
            assert_eq!(reg.get_by_code(spec.code).unwrap().id, spec.id);
        }
    }

    #[test]
    fn test_alias_normalization_maps_variants_to_single_canonical_id() {
        let reg = ThreatCategoryRegistry::global();

        let cases: &[(&[&str], ThreatCategoryId)] = &[
            (&["Шахед", "шахед", "  «Shahed-136»  ", "Герань–2", "бпла типу Shahed"], ThreatCategoryId::Shahed),
            (&["Реактивний шахед", "Shahed 238", "Герань-3", "JET_SHAHED"], ThreatCategoryId::JetShahed),
            (&["Бандероль", "Banderol", "S8000", "S-8000", "С-8000"], ThreatCategoryId::Banderol),
            (&["FPV-дрон", "FPV", "фпв дрон", "fpv-drone", "ФПВ"], ThreatCategoryId::FpvDrone),
            (&["Розвідник", "Орлан-10", "ZALA", "Supercam", "recon uav"], ThreatCategoryId::ReconUav),
            (&["Авіація", "МіГ-31К", "Ту-95МС", "Су-34", "aviation"], ThreatCategoryId::Aviation),
            (&["Крилата ракета", "Калібр", "Х-101", "х - 101", "X-101", "Kh-555", "Х-59", "Х-69", "Іскандер-К"], ThreatCategoryId::CruiseMissile),
            (&["Балістика", "Іскандер-М", "KN-23", "Кинджал", "Х-47М2", "Циркон", "С-300", "S-400"], ThreatCategoryId::Ballistic),
            (&["Швидкісна ціль", "High-Speed Target", "швидкісна", "fast target"], ThreatCategoryId::HighSpeedTarget),
            (&["КАБ", "KAB", "УМПК", "керована авіабомба", "Guided Bomb"], ThreatCategoryId::Kab),
            (&["Невідома ціль", "unknown", "unidentified", "невідомий тип"], ThreatCategoryId::Unknown),
        ];

        for (variants, expected) in cases {
            for &raw in *variants {
                assert_eq!(
                    reg.classify(Some(raw)),
                    *expected,
                    "variant '{raw}' must map to {expected:?}"
                );
            }
        }
    }

    #[test]
    fn test_no_guessing_on_missing_generic_or_ambiguous_inputs() {
        let reg = ThreatCategoryRegistry::global();
        let ambiguous = [
            None,
            Some(""),
            Some("   "),
            Some("air_raid"),
            Some("artillery_shelling"),
            Some("urban_fights"),
            Some("chemical"),
            Some("nuclear"),
            Some("drone"),
            Some("бпла"),
            Some("дрон"),
            Some("ракета"),
            Some("missile"),
            Some("іскандер"),
            Some("ціль"),
            Some("загроза"),
            Some("щось летить у бік шахед-напрямку"),
        ];
        for raw in ambiguous {
            assert_eq!(
                reg.classify(raw),
                ThreatCategoryId::Unknown,
                "must NOT guess category for {raw:?}"
            );
        }
    }

    #[test]
    fn test_provider_capabilities_do_not_simulate_unsupported_categories() {
        let mut reg = ThreatCategoryRegistry::new();

        // Built-in administrative-only providers MUST NOT simulate categories
        for pid in ["ubilling", "neptun", "alerts_in_ua"] {
            assert!(!reg.provider_supports_category(pid, ThreatCategoryId::Shahed));
            assert!(reg.supported_categories(pid).is_empty());
            assert_eq!(
                reg.classify_for_provider(pid, Some("Shahed-136")),
                ThreatCategoryId::Unknown
            );
            assert_eq!(
                reg.classify_for_provider(pid, Some("air_raid")),
                ThreatCategoryId::Unknown
            );
        }

        // Custom provider with limited supported subset + custom alias
        let caps = ProviderThreatCapabilities::with_categories(
            "custom_feed",
            [ThreatCategoryId::Shahed, ThreatCategoryId::Ballistic],
        )
        .with_custom_alias("type_sh", ThreatCategoryId::Shahed);
        reg.register_provider_capabilities(caps);

        assert_eq!(
            reg.classify_for_provider("custom_feed", Some("type_sh")),
            ThreatCategoryId::Shahed
        );
        assert_eq!(
            reg.classify_for_provider("custom_feed", Some("Іскандер-М")),
            ThreatCategoryId::Ballistic
        );
        // Unsupported category for custom_feed MUST stay Unknown
        assert_eq!(
            reg.classify_for_provider("custom_feed", Some("Х-101")),
            ThreatCategoryId::Unknown
        );
    }

    #[test]
    fn test_unified_json_provider_and_reconcile_preserve_categories_without_guessing() {
        let json_a = r#"{
            "source": "Feed A",
            "territories": [
                {"id": "UA32000000000030281", "level": "oblast", "widget_id": "kyiv_oblast", "state": "alert", "threat_category": "Герань-2"},
                {"id": "UA63000000000041885", "level": "oblast", "widget_id": "kharkiv", "state": "alert", "threat_category": "КАБ"},
                {"id": "UA18000000000041385", "level": "oblast", "widget_id": "zhytomyr", "state": "alert", "alert_type": "air_raid"},
                {"id": "UA56000000000066151", "level": "oblast", "widget_id": "rivne", "state": "clear"}
            ]
        }"#;
        let json_b = r#"{
            "source": "Feed B",
            "territories": [
                {"id": "UA32000000000030281", "level": "oblast", "widget_id": "kyiv_oblast", "state": "alert", "threat_category": "Shahed-136"},
                {"id": "UA63000000000041885", "level": "oblast", "widget_id": "kharkiv", "state": "alert", "threat_category": "Х-101"}
            ]
        }"#;

        let p_a = LocalJsonProvider::from_json_str("feed_a", "Feed A", json_a);
        let p_b = LocalJsonProvider::from_json_str("feed_b", "Feed B", json_b);
        let r_a = verify_provider_contract(&p_a, FetchOptions::default()).unwrap();
        let r_b = verify_provider_contract(&p_b, FetchOptions::default()).unwrap();

        assert_eq!(r_a.record_for_widget_id("kyiv_oblast").unwrap().threat_category, Some(ThreatCategoryId::Shahed));
        assert_eq!(r_a.record_for_widget_id("kharkiv").unwrap().threat_category, Some(ThreatCategoryId::Kab));
        assert_eq!(r_a.record_for_widget_id("zhytomyr").unwrap().threat_category, None);
        assert_eq!(
            r_a.record_for_widget_id("zhytomyr").unwrap().effective_threat_category(),
            Some(ThreatCategoryId::Unknown)
        );
        assert_eq!(r_a.record_for_widget_id("rivne").unwrap().effective_threat_category(), None);

        let (combined, report) = reconcile_responses(&[&r_a, &r_b]);
        assert!(!report.has_conflicts()); // both agree on alert state
        assert_eq!(combined.active_count(AdminLevel::Oblast), 3);
        // Kyiv agrees: Герань-2 == Shahed-136 -> Shahed
        assert_eq!(
            combined.record_for_widget_id("kyiv_oblast").unwrap().threat_category,
            Some(ThreatCategoryId::Shahed)
        );
        // Kharkiv disagrees: КАБ vs Х-101 -> Unknown (no guessing!)
        assert_eq!(
            combined.record_for_widget_id("kharkiv").unwrap().threat_category,
            Some(ThreatCategoryId::Unknown)
        );
        assert_eq!(combined.state_for_widget_id("rivne"), TerritoryAlertState::Clear);
    }

    #[test]
    fn test_offscreen_direct2d_draws_all_11_threat_icons_dark_and_light() {
        let d2d = D2dContext::new().expect("D2D context");
        let mut surf = LayeredSurface::new();
        assert!(surf.ensure(260, 64));
        let reg = ThreatCategoryRegistry::global();

        let render_row = |s: &mut LayeredSurface, is_light: bool| -> Vec<u8> {
            assert!(s.begin_draw(&d2d, 1.0));
            for (idx, spec) in reg.all().iter().enumerate() {
                let cx = 14.0 + idx as f32 * 22.0;
                d2d.draw_threat_icon(spec.icon, cx, 32.0, 14.0, spec.colors.fg(is_light), 1.4);
            }
            unsafe {
                let _ = d2d.dc_rt.EndDraw(None, None);
            }
            s.copy_bgra_pixels().expect("bgra pixels")
        };

        let px_dark = render_row(&mut surf, false);
        let px_light = render_row(&mut surf, true);
        assert!(px_dark.iter().any(|&b| b != 0));
        assert!(px_light.iter().any(|&b| b != 0));
        assert_ne!(px_dark, px_light);
    }
}
