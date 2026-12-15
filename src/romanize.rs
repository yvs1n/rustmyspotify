// Pure-Rust lyric romanization for Korean (Revised Romanization), Japanese Kana
// (Modified Hepburn), and Cyrillic (Russian/Ukrainian).
//
// Clean-room Rust implementation inspired by ShadeTube (shadesofdeath, BSD 4-Clause).

const HANGUL_INI: [&str; 19] = [
    "g", "kk", "n", "d", "tt", "r", "m", "b", "pp", "s", "ss", "", "j", "jj", "ch", "k", "t", "p",
    "h",
];

const HANGUL_MED: [&str; 21] = [
    "a", "ae", "ya", "yae", "eo", "e", "yeo", "ye", "o", "wa", "wae", "oe", "yo", "u", "wo", "we",
    "wi", "yu", "eu", "ui", "i",
];

const HANGUL_FIN: [&str; 28] = [
    "", "k", "k", "ks", "n", "nj", "nh", "t", "l", "lk", "lm", "lb", "ls", "lt", "lp", "lh", "m",
    "p", "ps", "t", "t", "ng", "t", "t", "k", "t", "p", "t",
];

pub fn needs_romanization(text: &str) -> bool {
    text.chars().any(|c| {
        let u = c as u32;
        (0xAC00..=0xD7A3).contains(&u)
            || (0x3040..=0x30FF).contains(&u)
            || (0x0400..=0x052F).contains(&u)
    })
}

pub fn romanize_line(input: &str) -> Option<String> {
    if !needs_romanization(input) {
        return None;
    }
    let chars: Vec<char> = input.chars().collect();
    let mut out = String::with_capacity(input.len() * 2);
    let mut i = 0usize;

    while i < chars.len() {
        let ch = chars[i];
        let u = ch as u32;

        // Hangul Syllables (U+AC00..=U+D7A3)
        if (0xAC00..=0xD7A3).contains(&u) {
            let s = u - 0xAC00;
            let l = (s / 588) as usize;
            let v = ((s % 588) / 28) as usize;
            let t = (s % 28) as usize;

            // Liaison smoothing when next syllable begins with silent 'ㅇ' (l == 11)
            let prev_had_final = i > 0 && (0xAC00..=0xD7A3).contains(&(chars[i - 1] as u32));
            let _ = prev_had_final;

            let ini = if l == 5 && t == 0 && out.ends_with('l') {
                // Double 'ㄹ' -> ll/r smoothing kept simple: r when single onset
                "r"
            } else {
                HANGUL_INI[l]
            };
            out.push_str(ini);
            out.push_str(HANGUL_MED[v]);

            if t != 0 {
                // Check liaison with next Hangul vowel-initial syllable
                let next_vowel_initial = i + 1 < chars.len() && {
                    let nu = chars[i + 1] as u32;
                    (0xAC00..=0xD7A3).contains(&nu) && ((nu - 0xAC00) / 588) == 11
                };
                if next_vowel_initial && matches!(t, 1 | 4 | 7 | 8 | 16 | 17 | 19 | 20) {
                    let liaison = match t {
                        1 => "g",
                        4 => "n",
                        7 => "d",
                        8 => "r",
                        16 => "m",
                        17 => "b",
                        19 => "s",
                        20 => "ss",
                        _ => HANGUL_FIN[t],
                    };
                    out.push_str(liaison);
                } else {
                    out.push_str(HANGUL_FIN[t]);
                }
            }
            i += 1;
            continue;
        }

        // Japanese Hiragana / Katakana
        if is_kana(ch) {
            // Geminate sokuon っ / ッ
            if ch == 'っ' || ch == 'ッ' {
                if i + 1 < chars.len()
                    && let Some((_, next_rom)) = kana_token(&chars[i + 1..])
                    && let Some(first) = next_rom.chars().next()
                {
                    if first == 'c' && next_rom.starts_with("ch") {
                        out.push('t');
                    } else if first.is_ascii_alphabetic()
                        && !matches!(first, 'a' | 'i' | 'u' | 'e' | 'o' | 'n')
                    {
                        out.push(first);
                    }
                }
                i += 1;
                continue;
            }
            // Prolonged sound mark ー
            if ch == 'ー' {
                if let Some(last) = out.chars().last()
                    && matches!(last, 'a' | 'i' | 'u' | 'e' | 'o')
                {
                    out.push(last);
                }
                i += 1;
                continue;
            }
            // Syllabic n ん / ン
            if ch == 'ん' || ch == 'ン' {
                out.push('n');
                if i + 1 < chars.len()
                    && let Some((_, next_rom)) = kana_token(&chars[i + 1..])
                    && next_rom.starts_with(['a', 'i', 'u', 'e', 'o', 'y'])
                {
                    out.push('\'');
                }
                i += 1;
                continue;
            }

            if let Some((consumed, rom)) = kana_token(&chars[i..]) {
                out.push_str(rom);
                i += consumed;
                continue;
            }
        }

        // Cyrillic
        if (0x0400..=0x052F).contains(&u) {
            let word_start = i == 0 || !is_cyrillic(chars[i - 1]);
            let rom = romanize_cyrillic(ch, word_start);
            out.push_str(rom);
            i += 1;
            continue;
        }

        out.push(ch);
        i += 1;
    }

    let trimmed = out.trim().to_string();
    if trimmed.is_empty() || trimmed == input.trim() {
        None
    } else {
        Some(trimmed)
    }
}

fn is_cyrillic(c: char) -> bool {
    (0x0400..=0x052F).contains(&(c as u32))
}

fn is_kana(c: char) -> bool {
    let u = c as u32;
    (0x3040..=0x30FF).contains(&u)
}

fn to_hiragana(c: char) -> char {
    let u = c as u32;
    if (0x30A1..=0x30F6).contains(&u) {
        char::from_u32(u - 0x60).unwrap_or(c)
    } else {
        c
    }
}

fn kana_token(slice: &[char]) -> Option<(usize, &'static str)> {
    if slice.is_empty() {
        return None;
    }
    let c0 = to_hiragana(slice[0]);
    if slice.len() >= 2 {
        let c1 = to_hiragana(slice[1]);
        let pair = match (c0, c1) {
            ('き', 'ゃ') => Some("kya"),
            ('き', 'ゅ') => Some("kyu"),
            ('き', 'ょ') => Some("kyo"),
            ('ぎ', 'ゃ') => Some("gya"),
            ('ぎ', 'ゅ') => Some("gyu"),
            ('ぎ', 'ょ') => Some("gyo"),
            ('し', 'ゃ') => Some("sha"),
            ('し', 'ゅ') => Some("shu"),
            ('し', 'ょ') => Some("sho"),
            ('じ', 'ゃ') => Some("ja"),
            ('じ', 'ゅ') => Some("ju"),
            ('じ', 'ょ') => Some("jo"),
            ('ち', 'ゃ') => Some("cha"),
            ('ち', 'ゅ') => Some("chu"),
            ('ち', 'ょ') => Some("cho"),
            ('に', 'ゃ') => Some("nya"),
            ('に', 'ゅ') => Some("nyu"),
            ('に', 'ょ') => Some("nyo"),
            ('ひ', 'ゃ') => Some("hya"),
            ('ひ', 'ゅ') => Some("hyu"),
            ('ひ', 'ょ') => Some("hyo"),
            ('び', 'ゃ') => Some("bya"),
            ('び', 'ゅ') => Some("byu"),
            ('び', 'ょ') => Some("byo"),
            ('ぴ', 'ゃ') => Some("pya"),
            ('ぴ', 'ゅ') => Some("pyu"),
            ('ぴ', 'ょ') => Some("pyo"),
            ('み', 'ゃ') => Some("mya"),
            ('み', 'ゅ') => Some("myu"),
            ('み', 'ょ') => Some("myo"),
            ('り', 'ゃ') => Some("rya"),
            ('り', 'ゅ') => Some("ryu"),
            ('り', 'ょ') => Some("ryo"),
            ('ふ', 'ぁ') => Some("fa"),
            ('ふ', 'ぃ') => Some("fi"),
            ('ふ', 'ぇ') => Some("fe"),
            ('ふ', 'ぉ') => Some("fo"),
            ('て', 'ぃ') => Some("ti"),
            ('で', 'ぃ') => Some("di"),
            ('と', 'ぅ') => Some("tu"),
            ('ど', 'ぅ') => Some("du"),
            ('ヴ', 'ぁ') => Some("va"),
            ('ヴ', 'ぃ') => Some("vi"),
            ('ヴ', 'ぇ') => Some("ve"),
            ('ヴ', 'ぉ') => Some("vo"),
            ('う', 'ぃ') => Some("wi"),
            ('う', 'ぇ') => Some("we"),
            ('う', 'ぉ') => Some("wo"),
            ('し', 'ぇ') => Some("she"),
            ('じ', 'ぇ') => Some("je"),
            ('ち', 'ぇ') => Some("che"),
            _ => None,
        };
        if let Some(p) = pair {
            return Some((2, p));
        }
    }

    let single = match c0 {
        'あ' | 'ぁ' => "a",
        'い' | 'ぃ' => "i",
        'う' | 'ぅ' => "u",
        'え' | 'ぇ' => "e",
        'お' | 'ぉ' => "o",
        'か' => "ka",
        'き' => "ki",
        'く' => "ku",
        'け' => "ke",
        'こ' => "ko",
        'が' => "ga",
        'ぎ' => "gi",
        'ぐ' => "gu",
        'げ' => "ge",
        'ご' => "go",
        'さ' => "sa",
        'し' => "shi",
        'す' => "su",
        'せ' => "se",
        'そ' => "so",
        'ざ' => "za",
        'じ' => "ji",
        'ず' => "zu",
        'ぜ' => "ze",
        'ぞ' => "zo",
        'た' => "ta",
        'ち' => "chi",
        'つ' => "tsu",
        'て' => "te",
        'と' => "to",
        'だ' => "da",
        'ぢ' => "ji",
        'づ' => "zu",
        'で' => "de",
        'ど' => "do",
        'な' => "na",
        'に' => "ni",
        'ぬ' => "nu",
        'ね' => "ne",
        'の' => "no",
        'は' => "ha",
        'ひ' => "hi",
        'ふ' => "fu",
        'へ' => "he",
        'ほ' => "ho",
        'ば' => "ba",
        'び' => "bi",
        'ぶ' => "bu",
        'べ' => "be",
        'ぼ' => "bo",
        'ぱ' => "pa",
        'ぴ' => "pi",
        'ぷ' => "pu",
        'ぺ' => "pe",
        'ぽ' => "po",
        'ま' => "ma",
        'み' => "mi",
        'む' => "mu",
        'め' => "me",
        'も' => "mo",
        'や' | 'ゃ' => "ya",
        'ゆ' | 'ゅ' => "yu",
        'よ' | 'ょ' => "yo",
        'ら' => "ra",
        'り' => "ri",
        'る' => "ru",
        'れ' => "re",
        'ろ' => "ro",
        'わ' | 'ゎ' => "wa",
        'を' => "o",
        'ヴ' => "vu",
        '・' => " ",
        '、' => ", ",
        '。' => ". ",
        _ => return None,
    };
    Some((1, single))
}

fn romanize_cyrillic(ch: char, word_start: bool) -> &'static str {
    match ch {
        'А' => "A",
        'а' => "a",
        'Б' => "B",
        'б' => "b",
        'В' => "V",
        'в' => "v",
        'Г' => "G",
        'г' => "g",
        'Д' => "D",
        'д' => "d",
        'Е' => {
            if word_start {
                "Ye"
            } else {
                "E"
            }
        }
        'е' => {
            if word_start {
                "ye"
            } else {
                "e"
            }
        }
        'Ё' => "Yo",
        'ё' => "yo",
        'Ж' => "Zh",
        'ж' => "zh",
        'З' => "Z",
        'з' => "z",
        'И' => "I",
        'и' => "i",
        'Й' => "Y",
        'й' => "y",
        'К' => "K",
        'к' => "k",
        'Л' => "L",
        'л' => "l",
        'М' => "M",
        'м' => "m",
        'Н' => "N",
        'н' => "n",
        'О' => "O",
        'о' => "o",
        'П' => "P",
        'п' => "p",
        'Р' => "R",
        'р' => "r",
        'С' => "S",
        'с' => "s",
        'Т' => "T",
        'т' => "t",
        'У' => "U",
        'у' => "u",
        'Ф' => "F",
        'ф' => "f",
        'Х' => "Kh",
        'х' => "kh",
        'Ц' => "Ts",
        'ц' => "ts",
        'Ч' => "Ch",
        'ч' => "ch",
        'Ш' => "Sh",
        'ш' => "sh",
        'Щ' => "Shch",
        'щ' => "shch",
        'Ъ' | 'ъ' | 'Ь' | 'ь' => "",
        'Ы' => "Y",
        'ы' => "y",
        'Э' => "E",
        'э' => "e",
        'Ю' => "Yu",
        'ю' => "yu",
        'Я' => "Ya",
        'я' => "ya",
        'І' => "I",
        'і' => "i",
        'Ї' => "Yi",
        'ї' => "yi",
        'Є' => "Ye",
        'є' => "ye",
        'Ґ' => "G",
        'ґ' => "g",
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn romanizes_hangul_kana_and_cyrillic() {
        assert_eq!(
            romanize_line("안녕하세요").as_deref(),
            Some("annyeonghaseyo")
        );
        assert_eq!(romanize_line("さくら").as_deref(), Some("sakura"));
        assert_eq!(romanize_line("キッス").as_deref(), Some("kissu"));
        assert_eq!(romanize_line("Привет").as_deref(), Some("Privet"));
        assert_eq!(romanize_line("Just English"), None);
    }
}
