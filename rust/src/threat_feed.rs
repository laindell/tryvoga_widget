//! Switchable public aerial-threat text feeds (strictly administrative oblast/city level).
//!
//! Supported sources:
//! - `kpszsu` (default): Official Air Force of Ukraine (`https://t.me/s/kpszsu`)
//! - `war_monitor`: Monitor (`https://t.me/s/war_monitor`)
//! - `radar_raketaa`: Radar (`https://t.me/s/radar_raketaa`)
//! - `all`: All three channels merged (deduplicated, official `@kpszsu` preferred)
//! - `off`: Disabled (alert APIs only)
//!
//! STRICT CONSTRAINT: Parses ONLY confirmed threat categories and administrative
//! territories (oblasts/cities). NEVER extracts coordinates, headings, speeds,
//! flight routes, or triggers sirens.

use std::time::Instant;

use windows::core::PCWSTR;
use windows::Win32::Networking::WinHttp::{
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryDataAvailable,
    WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest,
    WinHttpSetTimeouts, WINHTTP_ACCESS_TYPE_DEFAULT_PROXY, WINHTTP_FLAG_SECURE,
    WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
};

use crate::api::{parse_iso_to_local, SimpleDateTime};
use crate::config::to_wide_null;
use crate::event_feed::{EventReliability, EventStatus, NewFeedEvent};
use crate::map_renderer::katottg_for_widget_id;
use crate::regions::region_by_id;
use crate::threat_categories::{ThreatCategoryId, ThreatCategoryRegistry};

const TELEGRAM_HOST: &str = "t.me";
const BROWSER_UA: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0 Safari/537.36";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThreatFeedSource {
    Kpszsu,
    WarMonitor,
    RadarRaketaa,
    All,
    Off,
}

impl ThreatFeedSource {
    pub const ALL: &'static [ThreatFeedSource] = &[
        ThreatFeedSource::Kpszsu,
        ThreatFeedSource::WarMonitor,
        ThreatFeedSource::RadarRaketaa,
        ThreatFeedSource::All,
        ThreatFeedSource::Off,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::Kpszsu => "kpszsu",
            Self::WarMonitor => "war_monitor",
            Self::RadarRaketaa => "radar_raketaa",
            Self::All => "all",
            Self::Off => "off",
        }
    }

    pub fn from_key(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "war_monitor" => Self::WarMonitor,
            "radar_raketaa" => Self::RadarRaketaa,
            "all" => Self::All,
            "off" | "none" => Self::Off,
            _ => Self::Kpszsu,
        }
    }

    pub fn display_label(self, en: bool) -> &'static str {
        match (self, en) {
            (Self::Kpszsu, false) => "ПС ЗСУ (@kpszsu) · офіційний",
            (Self::Kpszsu, true) => "Air Force (@kpszsu) · official",
            (Self::WarMonitor, false) => "Монітор (@war_monitor)",
            (Self::WarMonitor, true) => "Monitor (@war_monitor)",
            (Self::RadarRaketaa, false) => "Радар (@radar_raketaa)",
            (Self::RadarRaketaa, true) => "Radar (@radar_raketaa)",
            (Self::All, false) => "Усі 3 канали разом",
            (Self::All, true) => "All 3 channels",
            (Self::Off, false) => "Вимкнено (лише API тривог)",
            (Self::Off, true) => "Off (alert APIs only)",
        }
    }

    pub fn short_label(self, en: bool) -> &'static str {
        match (self, en) {
            (Self::Kpszsu, false) => "ПС ЗСУ",
            (Self::Kpszsu, true) => "AFU",
            (Self::WarMonitor, false) => "Монітор",
            (Self::WarMonitor, true) => "Monitor",
            (Self::RadarRaketaa, false) => "Радар",
            (Self::RadarRaketaa, true) => "Radar",
            (Self::All, false) => "Усі",
            (Self::All, true) => "All",
            (Self::Off, false) => "Вимк.",
            (Self::Off, true) => "Off",
        }
    }

    pub fn channels(self) -> &'static [&'static str] {
        match self {
            Self::Kpszsu => &["kpszsu"],
            Self::WarMonitor => &["war_monitor"],
            Self::RadarRaketaa => &["radar_raketaa"],
            Self::All => &["kpszsu", "war_monitor", "radar_raketaa"],
            Self::Off => &[],
        }
    }
}

pub fn channel_display_name(channel: &str) -> &'static str {
    match channel {
        "kpszsu" => "ПС ЗСУ (@kpszsu)",
        "war_monitor" => "Монітор (@war_monitor)",
        "radar_raketaa" => "Радар (@radar_raketaa)",
        _ => "Telegram",
    }
}

pub fn source_matches_config(event_source: &str, cfg_source: &str) -> bool {
    let mode = ThreatFeedSource::from_key(cfg_source);
    let src_low = event_source.to_ascii_lowercase();
    // Always show structured threats directly from Alerts.in.ua API
    if src_low.contains("alerts.in.ua") {
        return true;
    }
    match mode {
        ThreatFeedSource::Off => false,
        ThreatFeedSource::All => true,
        ThreatFeedSource::Kpszsu => src_low.contains("kpszsu"),
        ThreatFeedSource::WarMonitor => src_low.contains("war_monitor"),
        ThreatFeedSource::RadarRaketaa => src_low.contains("radar_raketaa"),
    }
}

#[derive(Debug, Clone)]
pub struct ThreatFeedFetchResult {
    pub events: Vec<NewFeedEvent>,
    pub latency_ms: u64,
    pub error: Option<String>,
}

fn decode_html_entities(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'&' {
            if let Some(semi_rel) = input[i..].find(';') {
                if semi_rel <= 12 {
                    let ent = &input[i + 1..i + semi_rel];
                    let decoded = match ent {
                        "amp" => Some('&'),
                        "lt" => Some('<'),
                        "gt" => Some('>'),
                        "quot" => Some('"'),
                        "apos" | "#39" | "#039" => Some('\''),
                        "nbsp" => Some(' '),
                        s if s.starts_with("#x") || s.starts_with("#X") => {
                            u32::from_str_radix(&s[2..], 16).ok().and_then(char::from_u32)
                        }
                        s if s.starts_with('#') => s[1..].parse::<u32>().ok().and_then(char::from_u32),
                        _ => None,
                    };
                    if let Some(ch) = decoded {
                        out.push(ch);
                        i += semi_rel + 1;
                        continue;
                    }
                }
            }
        }
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn clean_telegram_html_text(raw_html: &str) -> String {
    let with_breaks = raw_html
        .replace("<br/>", " ")
        .replace("<br />", " ")
        .replace("<br>", " ")
        .replace("<BR>", " ");
    let mut no_tags = String::with_capacity(with_breaks.len());
    let mut in_tag = false;
    for ch in with_breaks.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => no_tags.push(ch),
            _ => {}
        }
    }
    let decoded = decode_html_entities(&no_tags);
    decoded.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn is_word_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_' || ch == '-'
}

fn contains_word_token(haystack: &str, token: &str) -> bool {
    let mut start = 0;
    while let Some(rel) = haystack[start..].find(token) {
        let idx = start + rel;
        let end = idx + token.len();
        let before_ok = haystack[..idx]
            .chars()
            .next_back()
            .map(|c| !is_word_char(c))
            .unwrap_or(true);
        let after_ok = haystack[end..]
            .chars()
            .next()
            .map(|c| !is_word_char(c))
            .unwrap_or(true);
        if before_ok && after_ok {
            return true;
        }
        start = idx + token.chars().next().map(|c| c.len_utf8()).unwrap_or(1);
    }
    false
}

/// Strictly classifies confirmed aerial threat text into `(ThreatCategoryId, is_intercepted)`.
/// Returns `None` for all-clear, promo, summary, or ambiguous messages.
pub fn classify_threat_message(raw_text: &str, channel: &str) -> Option<(ThreatCategoryId, bool)> {
    let trimmed = raw_text.trim();
    if trimmed.is_empty() || trimmed.chars().count() > 450 {
        return None;
    }
    let low = trimmed
        .to_lowercase()
        .replace('’', "'")
        .replace('ʼ', "'")
        .replace('`', "'")
        .replace('–', "-")
        .replace('—', "-");

    // Filter out all-clear, summaries, donations, and non-alert posts
    for skip in [
        "відбій",
        "відбої",
        "чисто",
        "спокійно",
        "за ніч",
        "підсумк",
        "звіт",
        "збір",
        "донат",
        "підтримати",
        "реквізит",
        "повітряні сили повідомляють про",
        "картку",
        "монобанк",
        "підпишись",
        "підписуйтесь",
    ] {
        if low.contains(skip) {
            return None;
        }
    }

    let category = if (low.contains("реактивн")
        && (low.contains("бпла") || low.contains("шахед") || low.contains("дрон")))
        || low.contains("герань-3")
        || low.contains("дан-м")
    {
        ThreatCategoryId::JetShahed
    } else if low.contains("бандероль") || low.contains("s8000") {
        ThreatCategoryId::Banderol
    } else if contains_word_token(&low, "fpv") || contains_word_token(&low, "фпв") {
        ThreatCategoryId::FpvDrone
    } else if low.contains("розвідник")
        || low.contains("розвідувальн")
        || low.contains("орлан")
        || low.contains("zala")
        || low.contains("supercam")
        || low.contains("суперкам")
        || low.contains("форпост")
        || low.contains("мерлін")
    {
        ThreatCategoryId::ReconUav
    } else if contains_word_token(&low, "каб")
        || contains_word_token(&low, "каби")
        || contains_word_token(&low, "кабів")
        || contains_word_token(&low, "кабом")
        || contains_word_token(&low, "кабами")
        || low.contains("умпб")
        || (low.contains("керован") && low.contains("бомб"))
        || low.contains("фаб-")
    {
        ThreatCategoryId::Kab
    } else if low.contains("швидкісн")
        || low.contains("кинджал")
        || low.contains("кінжал")
        || low.contains("циркон")
        || low.contains("онікс")
        || low.contains("оникс")
        || low.contains("х-47м2")
    {
        ThreatCategoryId::HighSpeedTarget
    } else if low.contains("балістик")
        || low.contains("балістичн")
        || low.contains("іскандер-м")
        || low.contains("искандер-м")
        || low.contains("с-300")
        || low.contains("с-400")
        || low.contains("kn-23")
    {
        ThreatCategoryId::Ballistic
    } else if low.contains("крилат")
        || low.contains("калібр")
        || low.contains("х-101")
        || low.contains("х-555")
        || low.contains("х-59")
        || low.contains("х-69")
        || low.contains("х-22")
        || low.contains("х-32")
        || low.contains("іскандер-к")
        || low.contains("ракет")
    {
        ThreatCategoryId::CruiseMissile
    } else if low.contains("міг-31")
        || low.contains("миг-31")
        || low.contains("ту-95")
        || low.contains("ту-22")
        || low.contains("ту-160")
        || (low.contains("тактичн") && low.contains("авіаці"))
        || low.contains("активність авіації")
        || low.contains("су-34")
        || low.contains("су-35")
    {
        ThreatCategoryId::Aviation
    } else if low.contains("шахед")
        || low.contains("shahed")
        || low.contains("герань")
        || low.contains("бпла")
        || low.contains("мопед")
    {
        ThreatCategoryId::Shahed
    } else {
        return None;
    };

    let has_active_verb = low.contains("загроз")
        || low.contains("курс")
        || low.contains("напрям")
        || low.contains("пуск")
        || low.contains("летит");
    let has_intercept_word = low.contains("збито")
        || low.contains("знищено")
        || low.contains("мінусовано")
        || low.contains("ліквідовано");
    let is_intercepted = channel == "kpszsu" && has_intercept_word && !has_active_verb;

    Some((category, is_intercepted))
}

/// Extracts administrative region `widget_id`s mentioned in a Ukrainian alert text.
pub fn extract_territories_from_text(raw_text: &str) -> Vec<&'static str> {
    let low = raw_text
        .to_lowercase()
        .replace('’', "'")
        .replace('ʼ', "'")
        .replace('`', "'");
    let mut found: Vec<&'static str> = Vec::new();
    let mut push_unique = |wid: &'static str| {
        if !found.contains(&wid) {
            found.push(wid);
        }
    };

    // Kyiv City vs Kyiv Oblast disambiguation
    let kyiv_city_hits = [
        "м. київ",
        "київ:",
        "над києвом",
        "у києві",
        "в києві",
        "на київ",
        "троєщин",
        "жуляни",
        "оболон",
        "позняк",
        "печерськ",
        "святошин",
        "дарниц",
        "голосіїв",
        "солом'ян",
        "поділ",
        "подолу",
        "виноградар",
        "теремк",
    ];
    let kyiv_oblast_hits = [
        "київщин",
        "київськ",
        "бориспіль",
        "буч",
        "бровар",
        "фастів",
        "біла церква",
        "білої церкви",
        "білу церкву",
        "ірпінь",
        "ірпен",
        "вишгород",
        "васильків",
        "обухів",
        "переяслав",
        "бородянк",
        "гостомел",
    ];
    let hit_kyiv_city = kyiv_city_hits.iter().any(|k| {
        if *k == "на київ" {
            contains_word_token(&low, k)
        } else {
            low.contains(k)
        }
    });
    let hit_kyiv_oblast = kyiv_oblast_hits.iter().any(|k| low.contains(k));
    if hit_kyiv_city {
        push_unique("kyiv_city");
    }
    if hit_kyiv_oblast {
        push_unique("kyiv_oblast");
    }

    const PATTERNS: &[(&str, &[&str])] = &[
        ("vinnytsia", &["вінниц", "вінниччин", "жмеринк", "козятин", "могилів-подільськ"]),
        ("volyn", &["волин", "луцьк", "ковель", "новеволинськ", "нововолинськ"]),
        ("dnipro", &["дніпропетр", "дніпровськ", "дніпра", "дніпрі", "дніпро", "кривий ріг", "криворіж", "кривим рогом", "павлоград", "нікопол", "кам'янськ", "синельників"]),
        ("donetsk", &["донеччин", "донецьк", "краматорськ", "слов'янськ", "покровськ", "костянтинівк", "добропілл", "бахмут"]),
        ("zhytomyr", &["житомир", "бердичів", "коростен", "звягел", "малин"]),
        ("zakarpattia", &["закарпат", "ужгород", "мукачев", "хуст", "берегів"]),
        ("zaporizhzhia", &["запоріз", "запоріжж", "мелітопол", "бердянськ", "орехів", "оріхів", "гуляйпол"]),
        ("ivano_frankivsk", &["івано-франків", "прикарпат", "коломи", "калуш", "надірн", "надвірн"]),
        ("kirovohrad", &["кіровоград", "кропивниц", "олександрі", "світловодськ", "знам'янк"]),
        ("luhansk", &["луганськ", "луганщин", "сєвєродонецьк", "сіверськодонецьк", "старобільськ"]),
        ("lviv", &["львів", "львова", "дрогобич", "стрий", "червоноград", "шептицьк", "яворів", "самбір", "золочів"]),
        ("mykolaiv", &["миколаїв", "вознесенськ", "первомайськ", "баштанк", "очаків"]),
        ("odesa", &["одес", "одещ", "ізмаїл", "чорноморськ", "білгород-дністр", "болград", "подільськ", "заток"]),
        ("poltava", &["полтав", "кременчук", "миргород", "лубн", "лубен", "горішні плавні"]),
        ("rivne", &["рівнен", "рівн", "сарно", "сарн", "дубен", "вараш"]),
        ("sumy", &["сумськ", "сумщин", "суми", "шостк", "конотоп", "охтирк", "ромен", "ромни", "глухів"]),
        ("ternopil", &["терноп", "чортків", "кременец"]),
        ("kharkiv", &["харків", "харков", "ізюм", "куп'янськ", "чугуїв", "лозов", "балаклі", "берестин"]),
        ("kherson", &["херсон", "берислав", "генічеськ", "каховк", "скадовськ"]),
        ("khmelnytskyi", &["хмельниц", "старокостянтин", "кам'янець-поділ", "шепетівк"]),
        ("cherkasy", &["черкас", "умань", "сміл", "золотонош", "канів"]),
        ("chernivtsi", &["чернів", "буковин"]),
        ("chernihiv", &["чернігів", "ніжин", "прилук", "корківк", "корюківк", "новгород-сівер"]),
        ("crimea", &["крим", "сімферопол", "джанкой", "керч", "євпатор", "феодос", "ялт"]),
        ("sevastopol", &["севастопол"]),
    ];

    for &(wid, stems) in PATTERNS {
        if stems.iter().any(|st| low.contains(st)) {
            push_unique(wid);
        }
    }

    // Fallback for bare "київ" when neither city nor oblast specific phrase matched
    if !hit_kyiv_city && !hit_kyiv_oblast && contains_word_token(&low, "київ") {
        push_unique("kyiv_city");
    }

    found
}

fn extract_between<'a>(haystack: &'a str, start_marker: &str, end_marker: &str) -> Option<&'a str> {
    let s = haystack.find(start_marker)? + start_marker.len();
    let e = haystack[s..].find(end_marker)? + s;
    Some(&haystack[s..e])
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(max_chars.saturating_sub(1)).collect::<String>())
    }
}

/// Parses public Telegram web-preview HTML (`https://t.me/s/<channel>`) into `NewFeedEvent` items.
pub fn parse_telegram_channel_html(
    channel: &str,
    html: &str,
    now_local: SimpleDateTime,
    local_utc_offset_sec: i64,
) -> Vec<NewFeedEvent> {
    let blocks: Vec<&str> = html.split("tgme_widget_message_wrap").collect();
    if blocks.len() <= 1 {
        return Vec::new();
    }
    let marker = format!("data-post=\"{channel}/");
    let src_name = channel_display_name(channel);
    let reliability = if channel == "kpszsu" {
        EventReliability::Official
    } else {
        EventReliability::Unconfirmed
    };
    let reg = ThreatCategoryRegistry::global();
    let mut out = Vec::new();

    for block in blocks.iter().skip(1).rev().take(20) {
        let Some(post_id) = extract_between(block, &marker, "\"") else {
            continue;
        };
        let dt_raw = extract_between(block, "datetime=\"", "\"");
        let reported_at = dt_raw.and_then(|s| parse_iso_to_local(s, local_utc_offset_sec));

        let Some(tx_start_rel) = block.find("tgme_widget_message_text") else {
            continue;
        };
        let after_cls = &block[tx_start_rel..];
        let Some(gt_rel) = after_cls.find('>') else {
            continue;
        };
        let inner_start = &after_cls[gt_rel + 1..];
        let Some(div_end) = inner_start.find("</div>") else {
            continue;
        };
        let clean_text = clean_telegram_html_text(&inner_start[..div_end]);

        let Some((category, is_intercepted)) = classify_threat_message(&clean_text, channel) else {
            continue;
        };
        let territories = extract_territories_from_text(&clean_text);
        if territories.is_empty() {
            continue;
        }
        let spec = reg.get(category);
        let summary_uk = truncate_chars(&clean_text, 160);

        for wid in territories {
            let Some(kat) = katottg_for_widget_id(wid) else {
                continue;
            };
            let Some(rinfo) = region_by_id(wid) else {
                continue;
            };
            let status = if is_intercepted {
                EventStatus::Intercepted
            } else {
                EventStatus::Active
            };
            out.push(NewFeedEvent {
                event_id: Some(format!("tg:{channel}:{post_id}:{wid}")),
                category,
                territory_id: kat.to_string(),
                oblast_widget_id: Some(wid.to_string()),
                territory_name_uk: rinfo.name_uk.to_string(),
                territory_name_en: rinfo.name_en.to_string(),
                source: src_name.to_string(),
                received_at: now_local,
                reported_at,
                status,
                reliability,
                summary_uk: summary_uk.clone(),
                summary_en: format!("{} · {}", spec.name_en, rinfo.name_en),
                interception_confirmed: is_intercepted,
                interception_confirmed_by: if is_intercepted {
                    Some(src_name.to_string())
                } else {
                    None
                },
            });
        }
    }

    out
}

fn winhttp_get_telegram(channel: &str, timeout_ms: i32) -> Result<(String, u64), String> {
    let start = Instant::now();
    let ua = to_wide_null(BROWSER_UA);
    let host_w = to_wide_null(TELEGRAM_HOST);
    let path_w = to_wide_null(&format!("/s/{channel}"));
    let verb_w = to_wide_null("GET");
    let hdr_w = to_wide_null("Accept: text/html\r\n");

    unsafe {
        let session = WinHttpOpen(
            PCWSTR(ua.as_ptr()),
            WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        );
        if session.is_null() {
            return Err("WinHttpOpen failed".to_string());
        }
        let _ = WinHttpSetTimeouts(session, timeout_ms, timeout_ms, timeout_ms, timeout_ms);
        let conn = WinHttpConnect(session, PCWSTR(host_w.as_ptr()), 443, 0);
        if conn.is_null() {
            let _ = WinHttpCloseHandle(session);
            return Err("WinHttpConnect failed".to_string());
        }
        let req = WinHttpOpenRequest(
            conn,
            PCWSTR(verb_w.as_ptr()),
            PCWSTR(path_w.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        );
        if req.is_null() {
            let _ = WinHttpCloseHandle(conn);
            let _ = WinHttpCloseHandle(session);
            return Err("WinHttpOpenRequest failed".to_string());
        }
        let sent = WinHttpSendRequest(
            req,
            Some(std::slice::from_raw_parts(hdr_w.as_ptr(), hdr_w.len() - 1)),
            None,
            0,
            0,
            0,
        );
        if sent.is_err() || WinHttpReceiveResponse(req, std::ptr::null_mut()).is_err() {
            let _ = WinHttpCloseHandle(req);
            let _ = WinHttpCloseHandle(conn);
            let _ = WinHttpCloseHandle(session);
            return Err("Telegram request failed".to_string());
        }
        let mut status_code: u32 = 0;
        let mut sz = std::mem::size_of::<u32>() as u32;
        let _ = WinHttpQueryHeaders(
            req,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some(&mut status_code as *mut _ as *mut _),
            &mut sz,
            std::ptr::null_mut(),
        );
        if status_code != 200 {
            let _ = WinHttpCloseHandle(req);
            let _ = WinHttpCloseHandle(conn);
            let _ = WinHttpCloseHandle(session);
            return Err(format!("HTTP {status_code}"));
        }

        let mut body = Vec::with_capacity(65536);
        loop {
            let mut avail: u32 = 0;
            if WinHttpQueryDataAvailable(req, &mut avail).is_err() || avail == 0 {
                break;
            }
            if body.len() + avail as usize > 1_500_000 {
                break;
            }
            let mut chunk = vec![0u8; avail as usize];
            let mut read: u32 = 0;
            if WinHttpReadData(req, chunk.as_mut_ptr() as *mut _, avail, &mut read).is_err()
                || read == 0
            {
                break;
            }
            body.extend_from_slice(&chunk[..read as usize]);
        }
        let _ = WinHttpCloseHandle(req);
        let _ = WinHttpCloseHandle(conn);
        let _ = WinHttpCloseHandle(session);

        let latency = start.elapsed().as_millis() as u64;
        let html = String::from_utf8_lossy(&body).into_owned();
        Ok((html, latency))
    }
}

/// Fetches aerial threat messages for the selected switchable source.
pub fn fetch_threat_feed(source: ThreatFeedSource, timeout_ms: i32) -> ThreatFeedFetchResult {
    let channels = source.channels();
    if channels.is_empty() {
        return ThreatFeedFetchResult {
            events: Vec::new(),
            latency_ms: 0,
            error: None,
        };
    }
    let start = Instant::now();
    let now_local = SimpleDateTime::now_local();
    let offset_sec = crate::api::local_utc_offset_seconds();
    let mut events = Vec::new();
    let mut errors = Vec::new();

    for &ch in channels {
        match winhttp_get_telegram(ch, timeout_ms) {
            Ok((html, _)) => {
                events.extend(parse_telegram_channel_html(ch, &html, now_local, offset_sec));
            }
            Err(e) => {
                errors.push(format!("@{ch}: {e}"));
            }
        }
    }

    // Prefer newest messages first, with official @kpszsu breaking ties
    events.sort_by(|a, b| {
        let ta = a.reported_at.unwrap_or(a.received_at).to_epoch_seconds();
        let tb = b.reported_at.unwrap_or(b.received_at).to_epoch_seconds();
        let oa = (a.reliability == EventReliability::Official) as u8;
        let ob = (b.reliability == EventReliability::Official) as u8;
        tb.cmp(&ta).then_with(|| ob.cmp(&oa))
    });

    ThreatFeedFetchResult {
        events,
        latency_ms: start.elapsed().as_millis() as u64,
        error: if errors.len() == channels.len() {
            Some(errors.join("; "))
        } else {
            None
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_classify_real_samples_and_filter_noise() {
        assert_eq!(
            classify_threat_message("🏍 Реактивні БпЛА на межі Одеської та Миколаївської областей", "kpszsu"),
            Some((ThreatCategoryId::JetShahed, false))
        );
        assert_eq!(
            classify_threat_message("🚀КАБи на Запоріжжя", "kpszsu"),
            Some((ThreatCategoryId::Kab, false))
        );
        assert_eq!(
            classify_threat_message("💣 2х нових УМПБ-5 повз Запоріжжя у напрямку Дніпро.", "war_monitor"),
            Some((ThreatCategoryId::Kab, false))
        );
        assert_eq!(
            classify_threat_message("❗️Реактивний БпЛА повз Тернопільщину в напрямку Львова/області.", "radar_raketaa"),
            Some((ThreatCategoryId::JetShahed, false))
        );
        assert_eq!(
            classify_threat_message("Зліт МіГ-31К з аеродрому Саваслейка", "kpszsu"),
            Some((ThreatCategoryId::Aviation, false))
        );
        assert_eq!(
            classify_threat_message("Загроза балістики з півдня!", "kpszsu"),
            Some((ThreatCategoryId::Ballistic, false))
        );
        assert_eq!(
            classify_threat_message("Крилата ракета Калібр в напрямку Києва", "kpszsu"),
            Some((ThreatCategoryId::CruiseMissile, false))
        );
        assert_eq!(
            classify_threat_message("Розвідувальний БпЛА Орлан над Херсонщиною", "kpszsu"),
            Some((ThreatCategoryId::ReconUav, false))
        );
        assert_eq!(
            classify_threat_message("Шахед збито над Київщиною", "kpszsu"),
            Some((ThreatCategoryId::Shahed, true))
        );
        // Unofficial channel must NEVER mark interception confirmed
        assert_eq!(
            classify_threat_message("Шахед збито над Київщиною", "war_monitor"),
            Some((ThreatCategoryId::Shahed, false))
        );
        // All-clear and donation posts are ignored
        assert_eq!(classify_threat_message("Відбій загрози БпЛА по Київській області", "kpszsu"), None);
        assert_eq!(classify_threat_message("Збір на FPV-дрони для бригади, донат на картку", "war_monitor"), None);
    }

    #[test]
    fn test_extract_territories_kyiv_disambiguation_and_multiple() {
        assert_eq!(
            extract_territories_from_text("Реактивні БпЛА на межі Одеської та Миколаївської областей"),
            vec!["mykolaiv", "odesa"]
        );
        assert_eq!(
            extract_territories_from_text("Київ: реактивний БпЛА над містом (Троєщина)"),
            vec!["kyiv_city"]
        );
        assert_eq!(
            extract_territories_from_text("БпЛА на Київщині біля Броварів"),
            vec!["kyiv_oblast"]
        );
        assert_eq!(
            extract_territories_from_text("КАБи на Запоріжжя та Дніпро"),
            vec!["dnipro", "zaporizhzhia"]
        );
    }

    #[test]
    fn test_parse_telegram_channel_html_and_utc_offset() {
        let html = r#"
        <div class="tgme_widget_message_wrap">
          <div data-post="kpszsu/108304">
            <div class="tgme_widget_message_text js-message_text">🏍Київ: реактивний БпЛА над містом (Троєщина)<br/>курс західний</div>
            <time datetime="2026-12-28T11:08:04+00:00"></time>
          </div>
        </div>
        <div class="tgme_widget_message_wrap">
          <div data-post="kpszsu/108305">
            <div class="tgme_widget_message_text">🚀КАБи на Запоріжжя</div>
            <time datetime="2026-12-28T11:11:36+00:00"></time>
          </div>
        </div>
        "#;
        let now = SimpleDateTime { year: 2026, month: 12, day: 28, hour: 13, minute: 15, second: 0 };
        let evs = parse_telegram_channel_html("kpszsu", html, now, 7200);
        assert_eq!(evs.len(), 2);
        assert_eq!(evs[0].category, ThreatCategoryId::Kab);
        assert_eq!(evs[0].oblast_widget_id.as_deref(), Some("zaporizhzhia"));
        assert_eq!(evs[0].reported_at.unwrap().hour, 13);
        assert_eq!(evs[0].reported_at.unwrap().minute, 11);
        assert_eq!(evs[1].category, ThreatCategoryId::JetShahed);
        assert_eq!(evs[1].oblast_widget_id.as_deref(), Some("kyiv_city"));
        assert_eq!(evs[1].reliability, EventReliability::Official);
    }
}
