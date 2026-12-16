//! The official names of the packs in both languages, for display only.
//! Codes without an entry are shown as they are.

use sims4friends_lang::{current, t, Language};

/// Code, English name, German name.
const NAMES: &[(&str, &str, &str)] = &[
    ("EP01", "Get to Work", "An die Arbeit!"),
    ("EP02", "Get Together", "Zeit für Freunde"),
    ("EP03", "City Living", "Großstadtleben"),
    ("EP04", "Cats & Dogs", "Hunde & Katzen"),
    ("EP05", "Seasons", "Jahreszeiten"),
    ("EP06", "Get Famous", "Werde berühmt"),
    ("EP07", "Island Living", "Inselleben"),
    ("EP08", "Discover University", "An die Uni"),
    ("EP09", "Eco Lifestyle", "Nachhaltig leben"),
    ("EP10", "Snowy Escape", "Ab ins Schneeparadies!"),
    ("EP11", "Cottage Living", "Landhaus-Leben"),
    ("EP12", "High School Years", "Highschool-Jahre"),
    ("EP13", "Growing Together", "Zusammen wachsen"),
    ("EP14", "Horse Ranch", "Pferderanch"),
    ("EP15", "For Rent", "Zu vermieten"),
    ("EP16", "Lovestruck", "Verliebt"),
    ("EP17", "Life & Death", "Leben & Tod"),
    ("EP18", "Businesses & Hobbies", "Vom Hobby zum Business"),
    ("EP19", "Enchanted by Nature", "Zauber der Natur"),
    ("EP20", "Adventure Awaits", "Auf ins Abenteuer"),
    ("EP21", "Royalty & Legacy", "Krone & Vermächtnis"),
    ("GP01", "Outdoor Retreat", "Outdoor-Leben"),
    ("GP02", "Spa Day", "Wellness-Tag"),
    ("GP03", "Dine Out", "Gaumenfreuden"),
    ("GP04", "Vampires", "Vampire"),
    ("GP05", "Parenthood", "Elternfreuden"),
    ("GP06", "Jungle Adventure", "Dschungel-Abenteuer"),
    ("GP07", "StrangerVille", "StrangerVille"),
    ("GP08", "Realm of Magic", "Reich der Magie"),
    ("GP09", "Star Wars: Journey to Batuu", "Star Wars: Reise nach Batuu"),
    ("GP10", "Dream Home Decorator", "Traumhaftes Innendesign"),
    ("GP11", "My Wedding Stories", "Meine Hochzeitsgeschichten"),
    ("GP12", "Werewolves", "Werwölfe"),
    ("SP01", "Luxury Party Stuff", "Luxus-Party"),
    ("SP02", "Perfect Patio Stuff", "Sonnenterrassen"),
    ("SP03", "Cool Kitchen Stuff", "Coole Küche"),
    ("SP04", "Spooky Stuff", "Grusel"),
    ("SP05", "Movie Hangout Stuff", "Heimkino"),
    ("SP06", "Romantic Garden Stuff", "Romantischer Garten"),
    ("SP07", "Kids Room Stuff", "Kinderzimmer"),
    ("SP08", "Backyard Stuff", "Gartenspaß"),
    ("SP09", "Vintage Glamour Stuff", "Vintage Glamour"),
    ("SP10", "Bowling Night Stuff", "Bowling-Abend"),
    ("SP11", "Fitness Stuff", "Fitness"),
    ("SP12", "Toddler Stuff", "Kleinkind"),
    ("SP13", "Laundry Day Stuff", "Waschtag"),
    ("SP14", "My First Pet Stuff", "Mein erstes Haustier"),
    ("SP15", "Moschino Stuff", "Moschino"),
    ("SP16", "Tiny Living Stuff", "Tiny Houses"),
    ("SP17", "Nifty Knitting", "Schick mit Strick"),
    ("SP18", "Paranormal Stuff", "Paranormale Phänomene"),
    ("SP20", "Throwback Fit Kit", "Retro Fit & Chic-Set"),
    ("FP01", "Holiday Celebration Pack", "Fröhliches Feiertags-Pack"),
];

/// The name of `code` in the language here, or the code itself.
pub fn name(code: &str) -> &str {
    name_in(current(), code)
}

fn name_in(language: Language, code: &str) -> &str {
    match NAMES.iter().find(|(c, ..)| *c == code) {
        Some((_, english, german)) => match language {
            Language::English => english,
            Language::German => german,
        },
        None => code,
    }
}

/// "Vampires, Seasons and 3 more"; "none" for an empty list.
pub fn list(codes: &[String], at_most: usize) -> String {
    let shown: Vec<&str> = codes.iter().take(at_most).map(|c| name(c)).collect();
    match codes.len() {
        0 => t!("none"),
        n if n > at_most && at_most == 0 => n.to_string(),
        n if n == at_most + 1 => t!("{packs} and 1 more", packs = shown.join(", ")),
        n if n > at_most => t!("{packs} and {count} more", packs = shown.join(", "), count = n - at_most),
        _ => shown.join(", "),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_lists() {
        let codes: Vec<String> = ["GP04", "EP05", "SP83"].map(String::from).to_vec();
        assert_eq!(list(&codes, 3), "Vampires, Seasons, SP83");
        assert_eq!(list(&codes, 1), "Vampires and 2 more");
        assert_eq!(list(&codes, 2), "Vampires, Seasons and 1 more");
        assert_eq!(list(&[], 2), "none");
        assert_eq!(name_in(Language::German, "EP05"), "Jahreszeiten");
        assert_eq!(name_in(Language::German, "SP83"), "SP83");
    }
}
