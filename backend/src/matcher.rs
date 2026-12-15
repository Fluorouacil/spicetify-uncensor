#[cfg(test)]
use crate::database::TrackEntry;

pub fn normalize_exact(input: &str) -> String {
    let lower = replace_yo(&input.to_lowercase());
    keep_alnum_spaces(&lower)
}

pub fn normalize_title(input: &str) -> String {
    let lower = replace_yo(&input.to_lowercase());
    let without_brackets = strip_brackets(&lower);
    let base = if without_brackets.trim().is_empty() {
        lower.replace(['(', ')', '[', ']'], " ")
    } else {
        without_brackets
    };
    let without_feat = strip_feat_suffix(&base);
    keep_alnum_spaces(without_feat)
}

pub fn normalize_artist(input: &str) -> String {
    let lower = replace_yo(&input.to_lowercase());
    let without_brackets = strip_brackets(&lower);
    let base = if without_brackets.trim().is_empty() {
        lower.replace(['(', ')', '[', ']'], " ")
    } else {
        without_brackets
    };
    keep_alnum_spaces(&base)
}

pub fn split_artists(input: &str) -> Vec<String> {
    split_artists_with(input, normalize_artist)
}

fn split_artists_exact(input: &str) -> Vec<String> {
    split_artists_with(input, normalize_exact)
}

fn split_artists_with(input: &str, norm: fn(&str) -> String) -> Vec<String> {
    let lower = replace_yo(&input.to_lowercase());
    let mut normalized = lower
        .replace(" feat. ", "\n")
        .replace(" feat ", "\n")
        .replace(" ft. ", "\n")
        .replace(" ft ", "\n")
        .replace(" featuring ", "\n")
        .replace(" x ", "\n");

    for sep in [',', '&', ';', '/'] {
        normalized = normalized.replace(sep, "\n");
    }

    normalized
        .lines()
        .map(norm)
        .filter(|s| !s.is_empty())
        .collect()
}

pub fn phonetic_key(input: &str) -> String {
    let lower = replace_yo(&input.to_lowercase());
    let mut out = String::with_capacity(lower.len());
    for ch in lower.chars() {
        if ('\u{0300}'..='\u{036f}').contains(&ch) {
            continue;
        }
        match ch {
            'а' | 'a' => out.push('a'),
            'б' | 'b' => out.push('b'),
            'в' | 'v' | 'w' => out.push('v'),
            'г' | 'g' => out.push('g'),
            'д' | 'd' => out.push('d'),
            'е' | 'э' | 'e' => out.push('e'),
            'ж' => out.push_str("zh"),
            'з' | 'z' => out.push('z'),
            'и' | 'й' | 'ы' | 'i' | 'y' | 'j' => out.push('i'),
            'к' | 'k' | 'q' => out.push('k'),
            'л' | 'l' => out.push('l'),
            'м' | 'm' => out.push('m'),
            'н' | 'n' => out.push('n'),
            'о' | 'o' => out.push('o'),
            'п' | 'p' => out.push('p'),
            'р' | 'r' => out.push('r'),
            'с' | 's' => out.push('s'),
            'т' | 't' => out.push('t'),
            'у' | 'u' => out.push('u'),
            'ф' | 'f' => out.push('f'),
            'х' | 'h' => out.push('h'),
            'ц' => out.push_str("ts"),
            'ч' => out.push_str("ch"),
            'ш' | 'щ' => out.push_str("sh"),
            'ю' => out.push_str("iu"),
            'я' => out.push_str("ia"),
            'c' => out.push('c'),
            'x' => out.push_str("ks"),
            'ь' | 'ъ' => {}
            _ if ch.is_ascii_digit() => out.push(ch),
            _ if ch.is_alphanumeric() => out.push(ch),
            _ => {}
        }
    }
    let normalized = out
        .replace("iy", "i")
        .replace("yi", "i")
        .replace("yu", "iu")
        .replace("ya", "ia")
        .replace("ye", "e")
        .replace("je", "e")
        .replace("ju", "iu")
        .replace("ja", "ia")
        .replace("ts", "c")
        .replace("tc", "c")
        .replace("shch", "sh");

    let mut deduped = String::with_capacity(normalized.len());
    let mut prev: Option<char> = None;
    for ch in normalized.chars() {
        if prev != Some(ch) {
            deduped.push(ch);
            prev = Some(ch);
        }
    }
    deduped
}

fn token_eq_or_phonetic(a: &str, b: &str) -> bool {
    if a.is_empty() || b.is_empty() {
        return false;
    }
    if a == b {
        return true;
    }
    let pa = phonetic_key(a);
    let pb = phonetic_key(b);
    pa.len() >= 3 && pa == pb
}

pub fn entry_matches_artist(
    entry_norm_artists: &[String],
    query_artists: &[String],
    full_query_artist: &str,
) -> bool {
    let artist_overlap = entry_norm_artists
        .iter()
        .any(|ea| query_artists.iter().any(|qa| qa == ea));
    if artist_overlap {
        return true;
    }
    !full_query_artist.is_empty() && entry_norm_artists.join(" ") == full_query_artist
}

pub fn exact_track_matches(
    req_artist: &str,
    req_title: &str,
    cand_title: &str,
    cand_uploader: Option<&str>,
    cand_artists: &[String],
) -> bool {
    let req_title_exact = normalize_exact(req_title);
    let req_title_norm = normalize_title(req_title);
    if req_title_exact.is_empty() && req_title_norm.is_empty() {
        return false;
    }

    let title_eq = |cand: &str| -> bool {
        let n = normalize_exact(cand);
        token_eq_or_phonetic(&n, &req_title_exact) || token_eq_or_phonetic(&n, &req_title_norm)
    };

    let req_artist_exact = normalize_exact(req_artist);
    let mut req_artist_set = split_artists(req_artist);
    let primary_req_artist = req_artist_set.first().cloned();
    req_artist_set.sort();
    req_artist_set.dedup();

    let artist_eq = |cand: &str| -> bool {
        let n = normalize_exact(cand);
        if n.is_empty() {
            return false;
        }
        if token_eq_or_phonetic(&n, &req_artist_exact) {
            return true;
        }
        let mut cand_set = split_artists_exact(cand);
        if cand_set.is_empty() || req_artist_set.is_empty() {
            return false;
        }
        if cand_set.len() == 1 {
            if let Some(primary) = primary_req_artist.as_deref() {
                if token_eq_or_phonetic(&cand_set[0], primary) {
                    return true;
                }
            }
        }
        cand_set.sort();
        cand_set.dedup();
        if cand_set == req_artist_set {
            return true;
        }
        cand_set.len() == req_artist_set.len()
            && cand_set
                .iter()
                .zip(req_artist_set.iter())
                .all(|(c, r)| token_eq_or_phonetic(c, r))
    };

    if title_eq(cand_title) {
        let artist_matches = cand_uploader.is_some_and(&artist_eq)
            || cand_artists.iter().any(|a| artist_eq(a))
            || (!cand_artists.is_empty() && artist_eq(&cand_artists.join(", ")));
        if artist_matches {
            return true;
        }
    }

    for sep in [" - ", " – ", " — "] {
        if let Some((left, right)) = cand_title.split_once(sep) {
            if (artist_eq(left) && title_eq(right)) || (artist_eq(right) && title_eq(left)) {
                return true;
            }
        }
    }

    false
}

const UNCENSORED_MARKERS: &[&str] = &[
    "нецензурная версия",
    "без цензуры",
    "без ценз",
    "полная версия",
    "старая версия",
    "no censorship",
    "no censor",
    "full version",
    "old version",
    "нецензурная",
    "uncensored",
    "uncensor",
    "оригинал",
    "original",
    "перезалив",
    "reupload",
    "explicit",
    "orig",
    "full",
    "слив",
    "leak",
    "og",
];

const UNWANTED_VARIANT_MARKERS: &[&str] = &[
    "bass boosted",
    "type beat",
    "speed up",
    "sped up",
    "nightcore",
    "slowed",
    "reverb",
    "remix",
    "rmx",
    "cover",
    "кавер",
    "instrumental",
    "инструментал",
    "minus",
    "минус",
    "karaoke",
    "караоке",
    "mashup",
    "мэшап",
    "acapella",
    "акапелла",
    "piano",
    "guitar",
    "snippet",
    "сниппет",
    "teaser",
    "концерт",
    "pitch",
    "clean",
    "censored",
    "цензура",
    "цензурная",
    "зацензурено",
    "8d",
    "live",
];

pub fn has_uncensored_tag(text: &str) -> bool {
    let spaced = keep_alnum_spaces(&replace_yo(&text.to_lowercase()));
    if spaced.is_empty() {
        return false;
    }
    let padded = format!(" {spaced} ");
    UNCENSORED_MARKERS
        .iter()
        .any(|marker| padded.contains(&format!(" {marker} ")))
}

fn contains_phrase(spaced: &str, phrase: &str) -> bool {
    if spaced.is_empty() {
        return false;
    }
    format!(" {spaced} ").contains(&format!(" {phrase} "))
}

fn strip_uncensored_markers(input: &str) -> String {
    let lower = replace_yo(&input.to_lowercase())
        .replace(" – ", " - ")
        .replace(" — ", " - ");

    let mut tokenized = String::with_capacity(lower.len() + 2);
    tokenized.push(' ');
    for ch in lower.chars() {
        if ('\u{0300}'..='\u{036f}').contains(&ch) {
            continue;
        }
        if ch.is_alphanumeric() || ch == '-' {
            tokenized.push(ch);
        } else {
            tokenized.push(' ');
        }
    }
    tokenized.push(' ');

    let normalized_ws = tokenized.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut padded = format!(" {normalized_ws} ");
    for marker in UNCENSORED_MARKERS {
        let needle = format!(" {marker} ");
        while padded.contains(&needle) {
            padded = padded.replace(&needle, " ");
        }
    }

    padded
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .trim_matches(['-', ' '])
        .to_string()
}

pub fn uncensored_reupload_matches(
    req_artist: &str,
    req_title: &str,
    cand_title: &str,
    cand_uploader: Option<&str>,
    cand_artists: &[String],
) -> bool {
    let req_title_spaced = normalize_exact(req_title);
    let stripped = strip_uncensored_markers(cand_title);
    let stripped_spaced = normalize_exact(&stripped);
    if stripped_spaced.is_empty() {
        return false;
    }

    for bad in UNWANTED_VARIANT_MARKERS {
        if contains_phrase(&stripped_spaced, bad) && !contains_phrase(&req_title_spaced, bad) {
            return false;
        }
    }

    if exact_track_matches(req_artist, req_title, &stripped, cand_uploader, cand_artists) {
        return true;
    }

    let req_title_norm = normalize_title(req_title);
    let artist_candidates = {
        let mut list = Vec::new();
        let full = normalize_exact(req_artist);
        if !full.is_empty() {
            list.push(full);
        }
        if let Some(primary) = split_artists(req_artist).into_iter().next() {
            if !list.contains(&primary) {
                list.push(primary);
            }
        }
        list
    };

    for artist in artist_candidates {
        for title in [&req_title_spaced, &req_title_norm] {
            if title.is_empty() {
                continue;
            }
            if token_eq_or_phonetic(&stripped_spaced, &format!("{artist} {title}"))
                || token_eq_or_phonetic(&stripped_spaced, &format!("{title} {artist}"))
            {
                return true;
            }
        }
    }

    false
}

#[cfg(test)]
pub fn find_match<'a>(
    tracks: &'a [TrackEntry],
    artist: &str,
    title: &str,
) -> Option<&'a TrackEntry> {
    let target_title = normalize_title(title);
    if target_title.is_empty() {
        return None;
    }

    let query_artists = split_artists(artist);
    let full_query_artist = normalize_artist(artist);
    if query_artists.is_empty() && full_query_artist.is_empty() {
        return None;
    }

    tracks.iter().find(|entry| {
        if entry.norm_title != target_title {
            return false;
        }
        entry_matches_artist(&entry.norm_artists, &query_artists, &full_query_artist)
    })
}

pub fn sanitize_filename(artist: &str, title: &str) -> String {
    let raw = format!("{} - {}", artist.trim(), title.trim());
    let mut cleaned = String::with_capacity(raw.len());
    let mut prev_space = false;

    for ch in raw.chars() {
        if ch.is_control() || matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') {
            if !prev_space && !cleaned.is_empty() {
                cleaned.push(' ');
                prev_space = true;
            }
            continue;
        }
        if ch.is_whitespace() {
            if !prev_space && !cleaned.is_empty() {
                cleaned.push(' ');
                prev_space = true;
            }
        } else {
            cleaned.push(ch);
            prev_space = false;
        }
    }

    let trimmed = cleaned.trim_end_matches([' ', '.']);
    let capped: String = trimmed.chars().take(180).collect();
    let final_stem = capped.trim_end_matches([' ', '.']).to_string();
    if final_stem.is_empty() {
        "track".to_string()
    } else {
        final_stem
    }
}

fn replace_yo(s: &str) -> String {
    s.replace("е\u{0308}", "е")
        .replace("и\u{0306}", "й")
        .replace('ё', "е")
}

fn strip_brackets(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut round_depth = 0usize;
    let mut square_depth = 0usize;

    for ch in input.chars() {
        match ch {
            '(' => round_depth += 1,
            ')' => {
                if round_depth > 0 {
                    round_depth -= 1;
                }
            }
            '[' => square_depth += 1,
            ']' => {
                if square_depth > 0 {
                    square_depth -= 1;
                }
            }
            _ if round_depth == 0 && square_depth == 0 => out.push(ch),
            _ => {}
        }
    }
    out
}

fn strip_feat_suffix(input: &str) -> &str {
    const MARKERS: [&str; 6] = [
        " feat.",
        " feat ",
        " ft.",
        " ft ",
        " featuring ",
        " prod.",
    ];
    let mut cut = input.len();
    for marker in MARKERS {
        if let Some(idx) = input.find(marker) {
            if idx < cut {
                cut = idx;
            }
        }
    }
    &input[..cut]
}

fn keep_alnum_spaces(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut prev_space = false;

    for ch in input.chars() {
        if ('\u{0300}'..='\u{036f}').contains(&ch) {
            continue;
        }
        if ch.is_alphanumeric() {
            out.push(ch);
            prev_space = false;
        } else if !prev_space && !out.is_empty() {
            out.push(' ');
            prev_space = true;
        }
    }

    out.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(title: &str, artists: &[&str]) -> TrackEntry {
        TrackEntry {
            yandex_id: "1".to_string(),
            title: title.to_string(),
            artists: artists.iter().map(|s| s.to_string()).collect(),
            cover_url: None,
            norm_title: normalize_title(title),
            norm_artists: artists.iter().map(|a| normalize_artist(a)).collect(),
        }
    }

    #[test]
    fn normalizes_yo_brackets_and_feat() {
        assert_eq!(normalize_title("Всё будет (Explicit)"), "все будет");
        assert_eq!(
            normalize_title("Ночной город feat. Кто-то [Remastered]"),
            "ночной город"
        );
        assert_eq!(normalize_title("(Вдох)"), "вдох");
    }

    #[test]
    fn matches_multi_artist_and_yo() {
        let db = vec![
            entry("Звёзды", &["ЛСП", "Oxxxymiron"]),
            entry("Таблетки", &["голодный"]),
        ];

        assert!(find_match(&db, "ЛСП, Feduk", "Звезды (feat. Oxxxymiron)").is_some());
        assert!(find_match(&db, "Голодный", "таблетки").is_some());
        assert!(find_match(&db, "Другой", "таблетки").is_none());
    }

    #[test]
    fn sanitizes_forbidden_filename_chars() {
        assert_eq!(
            sanitize_filename("AC/DC: Best", "Track? *1* \"Live\"... "),
            "AC DC Best - Track 1 Live"
        );
    }

    #[test]
    fn exact_match_handles_official_reuploads_and_rejects_variants() {
        assert!(exact_track_matches(
            "CUPSIZE",
            "ты уебалась головой",
            "ты уебалась головой",
            Some("CUPSIZE"),
            &[]
        ));
        assert!(exact_track_matches(
            "uglystephan",
            "Я люблю лин",
            "uglystephan - Я люблю лин",
            Some("some_reuploader"),
            &[]
        ));
        assert!(exact_track_matches(
            "ZOVetik, Nemichieff",
            "Отключили свет",
            "Отключили свет",
            Some("ZOVetik"),
            &[]
        ));
        assert!(!exact_track_matches(
            "CUPSIZE",
            "ты уебалась головой",
            "ты уебалась головой (sped up)",
            Some("CUPSIZE"),
            &[]
        ));
        assert!(!exact_track_matches(
            "CUPSIZE",
            "ты уебалась головой",
            "ты уебалась головой (slowed + reverb)",
            Some("CUPSIZE"),
            &[]
        ));
        assert!(!exact_track_matches(
            "CUPSIZE",
            "ты уебалась головой",
            "ты уебалась головой remix",
            Some("CUPSIZE"),
            &[]
        ));
        assert!(!exact_track_matches(
            "CUPSIZE",
            "ты уебалась головой",
            "ты уебалась головой",
            Some("Другой Артист"),
            &[]
        ));
        assert!(!exact_track_matches(
            "Платина",
            "Завидуют",
            "Завидуют - Платина (piano by bobbydamn!)",
            Some("bobbydamn1"),
            &[]
        ));
        assert!(exact_track_matches(
            "тёмный принц",
            "ты че обиделась",
            "те\u{0308}мныи\u{0306} принц - ты че обиделась",
            Some("reup"),
            &[]
        ));
    }

    #[test]
    fn uncensored_reupload_match_accepts_tags_and_rejects_variants() {
        assert!(uncensored_reupload_matches(
            "Pepel Nahudi",
            "AUDIODRAG",
            "Pepel Nahudi - AUDIODRAG (uncensored)",
            Some("reuploader"),
            &[]
        ));
        assert!(uncensored_reupload_matches(
            "Pepel Nahudi",
            "AUDIODRAG",
            "Pepel Nahudi - AUDIODRAG [без цензуры]",
            Some("someone"),
            &[]
        ));
        assert!(uncensored_reupload_matches(
            "Pepel Nahudi",
            "AUDIODRAG",
            "AUDIODRAG (оригинал)",
            Some("Pepel Nahudi"),
            &[]
        ));
        assert!(uncensored_reupload_matches(
            "Pepel Nahudi",
            "AUDIODRAG",
            "Pepel Nahudi AUDIODRAG без цензуры",
            Some("random_user"),
            &[]
        ));
        assert!(has_uncensored_tag("AUDIODRAG [без цензуры]"));
        assert!(!has_uncensored_tag("Pepel Nahudi - AUDIODRAG Speed Up"));

        assert!(!uncensored_reupload_matches(
            "Pepel Nahudi",
            "AUDIODRAG",
            "Pepel Nahudi - Audiodrag Speed Up",
            Some("kantri666"),
            &[]
        ));
        assert!(!uncensored_reupload_matches(
            "Pepel Nahudi",
            "AUDIODRAG",
            "AUDIODRAG (Cover)",
            Some("Pepel Nahudi"),
            &[]
        ));
        assert!(!uncensored_reupload_matches(
            "Pepel Nahudi",
            "AUDIODRAG",
            "Pepel Nahudi - AUDIODRAG (slowed + reverb)",
            Some("reup"),
            &[]
        ));
        assert!(!uncensored_reupload_matches(
            "Pepel Nahudi",
            "AUDIODRAG",
            "Pepel Nahudi - AUDIODRAG (clean)",
            Some("reup"),
            &[]
        ));
    }

    #[test]
    fn matches_cyrillic_and_latin_transliteration() {
        assert!(exact_track_matches(
            "тёмный принц",
            "ты че обиделась",
            "temnyy prints - ty che obidelas",
            Some("reup"),
            &[]
        ));
        assert!(exact_track_matches(
            "Платина",
            "Завидуют",
            "Zaviduyut",
            Some("Platina"),
            &[]
        ));
        assert!(uncensored_reupload_matches(
            "ЛСП",
            "Звёзды",
            "LSP - Zvezdy (uncensored)",
            Some("reup"),
            &[]
        ));
        assert!(!exact_track_matches(
            "ЛСП",
            "Звёзды",
            "LSP - Zvezdy (speed up)",
            Some("reup"),
            &[]
        ));
    }
}
