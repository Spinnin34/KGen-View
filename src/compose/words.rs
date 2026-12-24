//! The few words that the documents add by themselves.

const WORDS: [(&str, [&str; 6]); 10] = [
    // Spanish, English, French, German, Italian and Portuguese.
    (
        "contents",
        [
            "Contenido",
            "Contents",
            "Sommaire",
            "Inhalt",
            "Indice",
            "Conteúdo",
        ],
    ),
    (
        "figure",
        [
            "Figura",
            "Figure",
            "Figure",
            "Abbildung",
            "Figura",
            "Figura",
        ],
    ),
    (
        "table",
        ["Tabla", "Table", "Tableau", "Tabelle", "Tabella", "Tabela"],
    ),
    (
        "note",
        ["Nota", "Note", "Remarque", "Hinweis", "Nota", "Nota"],
    ),
    (
        "tip",
        ["Consejo", "Tip", "Astuce", "Tipp", "Suggerimento", "Dica"],
    ),
    (
        "important",
        [
            "Importante",
            "Important",
            "Important",
            "Wichtig",
            "Importante",
            "Importante",
        ],
    ),
    (
        "warning",
        [
            "Atención",
            "Warning",
            "Attention",
            "Achtung",
            "Attenzione",
            "Atenção",
        ],
    ),
    (
        "danger",
        [
            "Peligro", "Caution", "Danger", "Gefahr", "Pericolo", "Perigo",
        ],
    ),
    (
        "success",
        [
            "Correcto", "Success", "Réussi", "Erfolg", "Riuscito", "Sucesso",
        ],
    ),
    (
        "other",
        ["Otros", "Other", "Autres", "Sonstige", "Altri", "Outros"],
    ),
];

const MONTHS: [[&str; 12]; 6] = [
    [
        "enero",
        "febrero",
        "marzo",
        "abril",
        "mayo",
        "junio",
        "julio",
        "agosto",
        "septiembre",
        "octubre",
        "noviembre",
        "diciembre",
    ],
    [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ],
    [
        "janvier",
        "février",
        "mars",
        "avril",
        "mai",
        "juin",
        "juillet",
        "août",
        "septembre",
        "octobre",
        "novembre",
        "décembre",
    ],
    [
        "Januar",
        "Februar",
        "März",
        "April",
        "Mai",
        "Juni",
        "Juli",
        "August",
        "September",
        "Oktober",
        "November",
        "Dezember",
    ],
    [
        "gennaio",
        "febbraio",
        "marzo",
        "aprile",
        "maggio",
        "giugno",
        "luglio",
        "agosto",
        "settembre",
        "ottobre",
        "novembre",
        "dicembre",
    ],
    [
        "janeiro",
        "fevereiro",
        "março",
        "abril",
        "maio",
        "junho",
        "julho",
        "agosto",
        "setembro",
        "outubro",
        "novembro",
        "dezembro",
    ],
];

fn index(lang: &str) -> usize {
    match lang.get(..2).map(str::to_ascii_lowercase).as_deref() {
        Some("es") => 0,
        Some("fr") => 2,
        Some("de") => 3,
        Some("it") => 4,
        Some("pt") => 5,
        _ => 1,
    }
}

pub(super) fn get(lang: &str, word: &str) -> &'static str {
    WORDS
        .iter()
        .find(|(name, _)| *name == word)
        .map_or("", |(_, words)| words[index(lang)])
}

pub(super) fn today(lang: &str) -> String {
    let time = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    let (day, year) = (time.wDay, time.wYear);
    let at = index(lang);
    let month = MONTHS[at][usize::from(time.wMonth.clamp(1, 12)) - 1];
    match at {
        0 | 5 => format!("{day} de {month} de {year}"),
        1 => format!("{month} {day}, {year}"),
        3 => format!("{day}. {month} {year}"),
        _ => format!("{day} {month} {year}"),
    }
}

/// Decimal comma or point.
pub(super) fn decimal(lang: &str) -> char {
    if index(lang) == 1 { '.' } else { ',' }
}
