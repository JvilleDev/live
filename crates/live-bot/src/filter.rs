//! What a message contains. Everything here is text written by strangers.

use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};

/// Lowercase ASCII-like form: no accents, fancy alphabets, look-alike letters, `h0la` digits or
/// s p a c e d letters.
pub fn normalize(text: &str) -> String {
    let plain: String = text
        .nfkd()
        .filter(|c| !is_combining_mark(*c) && !matches!(c, '\u{200b}'..='\u{200f}' | '\u{2060}' | '\u{feff}' | '\u{e0000}'..='\u{e007f}'))
        .flat_map(char::to_lowercase)
        .map(look_alike)
        .collect();
    let mut words: Vec<String> = Vec::new();
    let mut spelled = String::new();
    for raw in plain.split(|c: char| !(c.is_alphanumeric() || c == '@' || c == '$')) {
        if raw.is_empty() {
            continue;
        }
        let has_letter = raw.chars().any(char::is_alphabetic);
        let word: String = raw.chars().map(|c| if has_letter { leet(c) } else { c }).collect();
        if word.chars().count() == 1 {
            spelled.push_str(&word);
        } else {
            if !spelled.is_empty() {
                words.push(std::mem::take(&mut spelled));
            }
            words.push(word);
        }
    }
    if !spelled.is_empty() {
        words.push(spelled);
    }
    words.join(" ")
}

/// Cyrillic and Greek letters that look Latin.
fn look_alike(c: char) -> char {
    match c {
        'а' | 'α' => 'a',
        'е' | 'ε' => 'e',
        'о' | 'ο' => 'o',
        'р' | 'ρ' => 'p',
        'с' => 'c',
        'х' | 'χ' => 'x',
        'у' => 'y',
        'і' | 'ι' => 'i',
        'ѕ' => 's',
        'ԁ' => 'd',
        'ո' => 'n',
        'ν' => 'v',
        'ɡ' => 'g',
        _ => c,
    }
}

fn leet(c: char) -> char {
    match c {
        '0' => 'o',
        '1' => 'i',
        '3' => 'e',
        '4' | '@' => 'a',
        '5' | '$' => 's',
        '7' => 't',
        _ => c,
    }
}

/// Endings that are a link wherever they appear.
const TLDS: &[&str] = &["com", "net", "org", "io", "gg", "ly", "xyz", "ru", "online", "shop", "store", "site", "top", "pro", "info", "link", "live", "app", "dev"];
/// Also ordinary words or easy typos, so they need a path or `www.` to count.
const WEAK_TLDS: &[&str] = &["tv", "co", "me", "to", "be", "es", "de", "ar", "cl", "pe", "mx"];

/// The domains mentioned, including `site . com` and `site dot com`.
pub fn domains(text: &str) -> Vec<String> {
    let mut joined: String = text.nfkc().flat_map(char::to_lowercase).collect();
    for dot in ["(dot)", "[dot]", "(.)", "[.]"] {
        joined = joined.replace(dot, ".");
    }
    // Spaces around a dot are only closed before an unambiguous ending.
    let words: Vec<&str> = joined.split_whitespace().collect();
    let mut tokens: Vec<String> = Vec::new();
    let mut i = 0;
    while i < words.len() {
        let ending = |w: &str| {
            let head: String = w.chars().take_while(|c| c.is_ascii_alphanumeric()).collect();
            TLDS.contains(&head.as_str())
        };
        if (words[i] == "." || words[i] == "dot") && i + 1 < words.len() && ending(words[i + 1]) && !tokens.is_empty() {
            let last = tokens.last_mut().unwrap();
            last.push('.');
            last.push_str(words[i + 1]);
            i += 2;
            continue;
        }
        tokens.push(words[i].to_string());
        i += 1;
    }
    tokens.iter().filter_map(|t| domain(t)).collect()
}

fn domain(token: &str) -> Option<String> {
    let explicit = token.contains("://") || token.starts_with("www.");
    let rest = token.split_once("://").map_or(token, |(_, r)| r);
    let end = rest.find(['/', '?', '#', ':']).unwrap_or(rest.len());
    let has_path = rest[end..].len() > 1;
    let host = rest[..end].rsplit('@').next()?.trim_matches(|c: char| !c.is_ascii_alphanumeric());
    let (name, tld) = host.rsplit_once('.')?;
    let label = |l: &str| !l.is_empty() && l.chars().all(|c| c.is_alphanumeric() || c == '-');
    if !name.split('.').all(label) {
        return None;
    }
    let known = TLDS.contains(&tld) || (WEAK_TLDS.contains(&tld) && (explicit || has_path));
    (known || (explicit && label(tld))).then(|| host.trim_start_matches("www.").to_string())
}

pub fn allowed(domain: &str, list: &[String]) -> bool {
    list.iter().any(|a| {
        let a = a.trim().to_lowercase();
        domain == a || domain.ends_with(&format!(".{a}"))
    })
}

const PRODUCTS: &[&str] = &["viewers", "viewer", "vievers", "followers", "follower", "follows", "primes", "prime", "subs", "views", "chatters", "chatbots", "espectadores", "seguidores", "suscriptores", "visitas"];
/// Words that only a seller uses next to a product.
const SELLING: &[&str] = &["buy", "cheap", "cheapest", "boost", "promote", "promotion", "sell", "selling", "comprar", "compra", "barato", "baratos", "vendo", "vendemos", "ofrezco", "ofrecemos", "promocion", "promociono"];
/// Words viewers also use, so they need a link too.
const PITCH: &[&str] = &["best", "free", "get", "want", "need", "quality", "mejores", "gratis", "quieres", "consigue", "necesitas"];

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Offer {
    None,
    /// Suspicious only together with a link.
    Weak,
    Strong,
}

/// Is the message advertising viewers, followers and the like?
pub fn offer(normalized: &str) -> Offer {
    let words: Vec<&str> = normalized.split(' ').collect();
    let compact: String = words.concat();
    let glued = |sellers: &[&str]| sellers.iter().any(|s| PRODUCTS.iter().any(|p| compact.contains(&format!("{s}{p}"))));
    let has = |list: &[&str]| words.iter().any(|w| list.contains(w));
    if (has(SELLING) && has(PRODUCTS)) || glued(SELLING) {
        Offer::Strong
    } else if (has(PITCH) && has(PRODUCTS)) || glued(PITCH) {
        Offer::Weak
    } else {
        Offer::None
    }
}

/// The banned phrase the message contains, matched on whole words.
pub fn banned<'a>(normalized: &str, phrases: &'a [String]) -> Option<&'a str> {
    let padded = format!(" {normalized} ");
    phrases.iter().map(String::as_str).find(|p| {
        let p = normalize(p);
        !p.is_empty() && padded.contains(&format!(" {p} "))
    })
}

pub fn shouting(text: &str, ratio: f32) -> bool {
    let letters = text.chars().filter(|c| c.is_alphabetic()).count();
    letters >= 15 && text.chars().filter(|c| c.is_uppercase()).count() as f32 > letters as f32 * ratio
}

pub fn symbols(text: &str, ratio: f32) -> bool {
    let all = text.chars().filter(|c| !c.is_whitespace()).count();
    all >= 15 && text.chars().filter(|c| !c.is_whitespace() && !c.is_alphanumeric()).count() as f32 > all as f32 * ratio
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disguises_are_undone() {
        assert_eq!(normalize("H0LA  v i e w e r s"), "hola viewers");
        assert_eq!(normalize("𝕔𝕙𝕖𝕒𝕡 vіеwеrs"), "cheap viewers");
        assert_eq!(normalize("¡Promoción!"), "promocion");
    }

    #[test]
    fn links_are_found() {
        assert_eq!(domains("mira https://www.Example.com/a"), ["example.com"]);
        assert_eq!(domains("entra en sitio . com ya"), ["sitio.com"]);
        assert_eq!(domains("sitio dot ru"), ["sitio.ru"]);
        assert_eq!(domains("streamboo(.)com"), ["streamboo.com"]);
        assert!(domains("hola.es que no. me dijo 3.5 si . es").is_empty());
        assert!(allowed("clips.twitch.tv", &["twitch.tv".into()]));
        assert!(!allowed("eviltwitch.tv", &["twitch.tv".into()]));
    }

    #[test]
    fn selling_is_told_from_chatting() {
        for spam in ["Cheap viewers on site", "Best viewers and primes, buy now", "comprar seguidores baratos", "ch3ap v1ewers", "cheapviewers"] {
            assert_eq!(offer(&normalize(spam)), Offer::Strong, "{spam}");
        }
        assert_eq!(offer(&normalize("quieres viewers gratis?")), Offer::Weak);
        for chat in ["hoy tienes muchos viewers", "gracias por el follow", "me suscribo con prime"] {
            assert_eq!(offer(&normalize(chat)), Offer::None, "{chat}");
        }
    }

    #[test]
    fn excess() {
        assert!(shouting("ESTO ES UN GRITO ENORME", 0.7));
        assert!(!shouting("JAJAJA", 0.7));
        assert!(symbols("!!!!!!!!!!??????????", 0.6));
        assert_eq!(banned("eres un bobo total", &["b0bo".into()]), Some("b0bo"));
        assert_eq!(banned("bobina", &["bobo".into()]), None);
    }
}
