//! What the page says about a state. The words of the rules and errors are in `cc-core`.

use cc_core::{Service, State};

/// On the label beside the name of the service.
pub const fn label(service: Service, state: State) -> &'static str {
    match (state, service) {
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
        State::Unknown => format!(
            "Nevieme, či sa video zverejnilo. Pozrite sa na účet {} a potom vyberte, čo ste tam našli.",
            service.name()
        ),
    })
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
    fn what_waits_in_tiktok_is_not_called_published() {
        assert_eq!(label(Service::Youtube, State::Published), "Zverejnené");
        assert_ne!(label(Service::Tiktok, State::Published), "Zverejnené");
    }

    #[test]
    fn an_unknown_result_is_not_called_a_failure() {
        let told = meaning(Service::Instagram, State::Unknown).unwrap();
        assert!(told.contains("Nevieme") && told.contains("Instagram"));
        assert_ne!(
            label(Service::Instagram, State::Unknown),
            label(Service::Instagram, State::Failed)
        );
    }
}
