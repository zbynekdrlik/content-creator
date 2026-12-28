//! What the page says about a state. The words of the rules and errors are in `cc-core`.

use cc_core::{NoteState, Service, State};

use crate::server;

/// On the label beside the name of the service.
pub const fn label(service: Service, state: State, by_hand: bool) -> &'static str {
    match (state, service) {
        (State::Draft, _) if by_hand => "Nahráva sa ručne",
        (State::Draft, _) => "Čaká na zverejnenie",
        (State::Publishing, _) => "Zverejňuje sa…",
        (State::Published, Service::Tiktok) => "Odoslané do aplikácie",
        (State::Published, _) => "Zverejnené",
        (State::Failed, _) => "Nepodarilo sa",
        (State::Unknown, _) => "Treba skontrolovať",
    }
}

/// What it means for the person, where the label is not enough.
pub fn meaning(service: Service, state: State) -> Option<String> {
    Some(match state {
        State::Draft | State::Published => return None,
        State::Publishing => {
            "Video sa odosiela, môže to trvať niekoľko minút. Stránku môžete zavrieť.".into()
        }
        State::Failed => "Nič sa nezverejnilo. Môžete to skúsiť znova.".into(),
        State::Unknown if service == Service::Tiktok => {
            "Nevieme, či video prišlo do aplikácie TikTok. Pozrite sa v nej medzi správy a potom vyberte, čo ste tam našli.".into()
        }
        State::Unknown => format!(
            "Nevieme, či sa video zverejnilo. Pozrite sa na účet {} a potom vyberte, čo ste tam našli.",
            service.name()
        ),
    })
}

/// When the service leaves it to the person.
pub const DOES_NOT_KNOW: &str =
    "Služba odpovedala, ale nevie, či tam video je. Ak ste sa pozreli na účet, môžete rozhodnúť.";

/// When the person has to decide without the service.
pub const SILENT: &str = "Služba nám neodpovedala, či tam video je. Pozrite sa na účet ešte raz. Ak tam video nie je, potvrďte to a budete ho môcť zverejniť znova. Ak by sa predsa len objavilo neskôr, vyšlo by dvakrát.";

/// Why "Video tam nie je" is off until `when`, a time of the day.
pub fn too_early(when: &str) -> String {
    format!(
        "Ak tam video nie je, počkajte a pozrite sa znova: službe môže spracovanie trvať aj 30 minút. Že tam nie je, sa dá potvrdiť od {when}."
    )
}

/// On the label of a note.
pub const fn note(state: NoteState) -> &'static str {
    match state {
        NoteState::Sent => "Odoslané",
        NoteState::Taken => "Pracuje sa na tom",
        NoteState::Done => "Hotové",
    }
}

/// `why` is what the server said, or that it said nothing.
pub fn not_sent(why: String) -> String {
    if why == server::SILENT {
        "Pripomienku sa nepodarilo odoslať. Text ostal v políčku, skúste to o chvíľu znova. Ak to nepomôže, načítajte stránku znova, text sa nestratí.".into()
    } else {
        format!("Pripomienka sa neodoslala, text ostal v políčku. {why}")
    }
}

/// "28. 12. o 19:05", with spaces that do not break the date.
pub fn when(day: u32, month: u32, hour: u32, minute: u32) -> String {
    format!("{day}.\u{a0}{month}. o\u{a0}{hour}:{minute:02}")
}

/// "Otvoriť na …"
pub const fn open(service: Service) -> &'static str {
    match service {
        Service::Instagram => "Otvoriť na Instagrame",
        Service::Facebook => "Otvoriť na Facebooku",
        Service::Youtube => "Otvoriť na YouTube",
        Service::Tiktok => "Otvoriť na TikToku",
    }
}

/// 2200 is "2 200", with a space that does not break.
pub fn number(n: usize) -> String {
    let digits = n.to_string();
    let mut told = String::new();
    for (place, digit) in digits.chars().enumerate() {
        if place > 0 && (digits.len() - place).is_multiple_of(3) {
            told.push('\u{a0}');
        }
        told.push(digit);
    }
    told
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_written_as_in_slovak() {
        for (n, told) in
            [(0, "0"), (999, "999"), (2200, "2\u{a0}200"), (1234567, "1\u{a0}234\u{a0}567")]
        {
            assert_eq!(number(n), told);
        }
    }

    #[test]
    fn a_time_is_written_as_in_slovak() {
        assert_eq!(when(28, 12, 9, 5), "28.\u{a0}12. o\u{a0}9:05");
    }

    #[test]
    fn a_note_that_was_not_sent_is_still_in_the_box() {
        for why in [server::SILENT, "Tento klip už na serveri nie je."] {
            assert!(not_sent(why.into()).contains("ostal v políčku"));
        }
    }

    #[test]
    fn an_unknown_result_on_tiktok_is_looked_for_in_the_app() {
        let told = meaning(Service::Tiktok, State::Unknown).unwrap();
        assert!(told.contains("medzi správy") && !told.contains("zverejnilo"));
    }

    #[test]
    fn what_waits_in_tiktok_is_not_called_published() {
        assert_eq!(label(Service::Youtube, State::Published, false), "Zverejnené");
        assert_ne!(label(Service::Tiktok, State::Published, false), "Zverejnené");
    }

    #[test]
    fn an_unknown_result_is_not_called_a_failure() {
        let told = meaning(Service::Instagram, State::Unknown).unwrap();
        assert!(told.contains("Nevieme") && told.contains("Instagram"));
        assert_ne!(
            label(Service::Instagram, State::Unknown, false),
            label(Service::Instagram, State::Failed, false)
        );
    }
}
