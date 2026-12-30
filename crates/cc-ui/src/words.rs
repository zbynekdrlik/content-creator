//! What the page says about a state. The words of the rules and errors are in `cc-core`.

use cc_core::api::{self, Connection, Visibility};
use cc_core::plan::{PlanState, Stop};
use cc_core::stats::{Measure, Seen, Span};
use cc_core::{NoteState, Service, State};

use jiff::civil::{Date, DateTime, Weekday};

use crate::server;

/// It is there, and the public does not see it.
const HIDDEN: &str = "Nahraté, nie je verejné";

/// The label beside the name of the service, and its colour.
pub fn label_of(post: &api::Post) -> (&'static str, &'static str) {
    match planned(post).map(|plan| (plan.state, &plan.stop)) {
        Some((PlanState::Waiting, None)) => ("planned", "Naplánované"),
        Some((PlanState::Waiting, Some(_))) => ("unknown", "Plán stojí"),
        Some((PlanState::Missed, _)) => ("failed", "Plán nevyšiel"),
        _ if post.is_hidden => ("unknown", HIDDEN),
        _ => {
            let by_hand = post.connection == Connection::ByHand;
            (post.state.key(), label(post.service, post.state, by_hand))
        }
    }
}

/// The plan of a post, where it says something beside the state: it waits or was missed while the
/// clip is not out, or it has begun what is told now.
pub fn planned(post: &api::Post) -> Option<&api::Plan> {
    let is_open = post.state.edit().is_ok();
    post.plan.as_ref().filter(|plan| is_open || plan.state == PlanState::Begun)
}

const fn label(service: Service, state: State, by_hand: bool) -> &'static str {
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

/// "utorok 29. 12. o 19:00", as it stands after "na". The year only when it is not `this`.
fn day_and_time(at: DateTime, this: i16) -> String {
    let day = match at.weekday() {
        Weekday::Monday => "pondelok",
        Weekday::Tuesday => "utorok",
        Weekday::Wednesday => "stredu",
        Weekday::Thursday => "štvrtok",
        Weekday::Friday => "piatok",
        Weekday::Saturday => "sobotu",
        Weekday::Sunday => "nedeľu",
    };
    let year = if at.year() == this { String::new() } else { format!("\u{a0}{}", at.year()) };
    format!("{day} {}{year} o\u{a0}{}:{:02}", self::day(at.date()), at.hour(), at.minute())
}

/// "v utorok 29. 12. o 19:00"
pub fn moment(at: DateTime, this_year: i16) -> String {
    let before = if at.weekday() == Weekday::Thursday { "vo" } else { "v" };
    format!("{before}\u{a0}{}", day_and_time(at, this_year))
}

/// As the browser's own field for a time wants it.
pub fn time_of(at: DateTime) -> String {
    format!("{:02}:{:02}", at.hour(), at.minute())
}

/// What a plan does. `when` is a [`moment`].
pub fn goes_out(service: Service, when: &str) -> String {
    match service {
        Service::Tiktok => format!("Do aplikácie TikTok príde {when}"),
        _ => format!("Vyjde {when}"),
    }
}

pub const fn some_minutes(service: Service) -> &'static str {
    match service {
        Service::Tiktok => {
            "Bude tam o niekoľko minút neskôr, keď sa video nahrá. Zverejníte ho potom v aplikácii."
        }
        _ => "Vidieť ho bude o niekoľko minút neskôr, keď sa nahrá a služba ho spracuje.",
    }
}

/// In the list, of a plan that `stop` stands against. The card says it with advice.
pub fn stopped(stop: &Stop, is_due: bool) -> String {
    let nothing = if is_due { "" } else { "Nič nevyjde. " };
    format!("{nothing}{}", stop.words())
}

/// On the card of the same plan, in the place of when it goes out.
pub fn was_for(at: DateTime, this_year: i16) -> String {
    format!("Plán na {}", day_and_time(at, this_year))
}

pub fn missed(plan: &api::Plan, this_year: i16) -> String {
    let (when, why) = (moment(plan.at, this_year), plan.why.as_deref().unwrap_or_default());
    format!("Podľa plánu malo video vyjsť {when}, ale nič sa nezverejnilo. {why}")
}

pub const AFTER_MISSED: &str = "Klip môžete zverejniť teraz alebo naplánovať znova.";

/// Of a plan that has begun; how it ended is told beside it.
pub fn was_planned(plan: &api::Plan, this_year: i16) -> String {
    let told = format!("Plán bol na {}.", day_and_time(plan.at, this_year));
    match plan.late {
        Some(late) => {
            format!("{told} Začalo sa to neskôr, {}.", moment(late, this_year))
        }
        None => told,
    }
}

/// While a plan waits.
pub const LOCKED: &str = "Text sa dá zmeniť, až keď plán zrušíte.";
pub const NOT_IN_PLAN: &str = "Vaše neuložené zmeny v pláne nie sú.";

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

/// Before a press: who will see the video. Nothing when everybody will.
pub const fn before(visibility: Visibility) -> Option<&'static str> {
    match visibility {
        Visibility::Public => None,
        Visibility::Unlisted => Some(
            "Video sa nahrá tak, že ho uvidí iba ten, kto má odkaz. Potom ho treba ešte zverejniť v YouTube Studiu.",
        ),
        Visibility::Private => Some(
            "Video sa nahrá ako súkromné, verejnosť ho zatiaľ neuvidí. Potom ho treba ešte zverejniť v YouTube Studiu.",
        ),
    }
}

/// After a person has said that the video is there. When the service says it, it tells this too.
pub const MAYBE_NOT_PUBLIC: &str = "Ak video ešte nie je verejné, zverejnite ho v YouTube Studiu.";

/// What the key "Pripojiť YouTube" does. `account` is the name of our account.
pub fn connect(account: Option<&str>) -> String {
    let channel = match account {
        Some(name) => format!("kanál {name}, na ktorý sa budú klipy nahrávať"),
        None => "kanál, na ktorý sa budú klipy nahrávať".into(),
    };
    format!(
        "Tlačidlo otvorí stránku Google. Vyberte na nej {channel}. Povolenie je iba na nahrávanie, videá sa ním nedajú zmazať. Nástroj staré videá nemení."
    )
}

/// When the login has ended although nothing was wrong with it.
pub const OVER: &str = "Prihlásenie na YouTube vypršalo alebo ho niekto zrušil. Pripojte ho znova.";

/// Google's page opens in the place of this one.
pub const SAVE_FIRST: &str =
    "Najprv uložte rozpísané texty, aj pri ostatných klipoch. Inak by sa stratili.";

/// Before the login that reads the numbers is connected.
pub const CONNECT_NUMBERS: &str = "Tlačidlo otvorí stránku Google. Vyberte na nej kanál, na ktorom klipy sú, a zaškrtnite obe povolenia. Dovoľujú iba čítať, nič sa nimi nedá zmeniť ani zmazať.";

/// Before the login for the comments is connected.
pub const CONNECT_COMMENTS: &str = "Tlačidlo otvorí stránku Google. Vyberte na nej kanál, na ktorom klipy sú. Potom tu uvidíte komentáre a budete môcť na ne odpovedať.";

/// What a person has to know before; the address where it can be taken away follows.
pub const COMMENTS_COULD: &str = "Pozor: toto povolenie by podľa pravidiel Google dovolilo videá aj mazať a meniť, užšie Google na odpovedanie nemá. Náš program ním iba číta komentáre a posiela odpovede, ktoré tu napíšete. Povolenie môžete kedykoľvek zrušiť v účte Google. Google tým môže odpojiť aj zverejňovanie a štatistiky, tie by potom bolo treba pripojiť znova. Zrušíte ho na stránke ";

/// Why "Nie je tam" is not there until `when`, a time of the day.
pub fn too_early_reply(when: &str) -> String {
    format!(
        "Ak odpoveď na YouTube nevidíte, počkajte: YouTube ju môže zverejniť aj neskôr. Že tam nie je, sa dá potvrdiť od {when}."
    )
}

/// Our own server has not said what came of an answer to a comment.
pub const REPLY_SILENT: &str = "Server neodpovedal, preto nevieme, či odpoveď odišla. Môžete znova stlačiť „Odpovedať“: tá istá odpoveď nevyjde dvakrát.";

/// Why a clip that is out has no numbers. `channel` is the one of the login.
pub fn seen(seen: &Seen, channel: Option<&str>, is_reading: bool) -> Option<String> {
    Some(match seen {
        Seen::Counted(_) => return None,
        Seen::NotRead if is_reading => "Načítava sa…".into(),
        Seen::NotRead => "Štatistiky sme ešte nenačítali.".into(),
        Seen::NoLink => {
            "Nevieme, ktoré video na YouTube to je, preto k nemu nemáme štatistiky. Že je zverejnené, potvrdil človek.".into()
        }
        Seen::OtherChannel(name) => format!(
            "Toto video je na kanáli {name}, ale štatistiky čítame z kanála {}. Preto ich nevidíme.",
            channel.unwrap_or("iného účtu")
        ),
        Seen::Missing => {
            "YouTube nám toto video neukázal. Je zmazané, alebo je súkromné na inom kanáli.".into()
        }
    })
}

/// "26. 12.", with a space that does not break.
pub fn day(date: Date) -> String {
    format!("{}.\u{a0}{}.", date.day(), date.month())
}

/// When the login for the numbers was taken away.
pub fn deletion(on: Date) -> String {
    format!("Ak štatistiky znova nepripojíte, uložené denné čísla sa {} zmažú.", day(on))
}

/// Which days the numbers are of, and when they were read. `since` is the day on which the one video
/// went out that they are about.
pub fn about_numbers(
    span: Span,
    read: Option<&str>,
    last: Option<Date>,
    since: Option<Date>,
) -> String {
    let read = read.map(|read| format!("Načítané {read}. ")).unwrap_or_default();
    let Some(last) = last else {
        return format!("{read}Čísla po dňoch dáva YouTube s oneskorením 2 až 3 dni.");
    };
    let until = day(last);
    let first = span.first(last).map(|first| since.map_or(first, |since| first.max(since)));
    // One that went out after that day has no days yet.
    match first.filter(|first| *first <= last) {
        Some(first) => format!(
            "{read}Čísla sú za dni {} až {until} Novšie dni dáva YouTube s oneskorením 2 až 3 dni.",
            day(first)
        ),
        None if span != Span::All => {
            format!("{read}Čísla po dňoch dáva YouTube s oneskorením 2 až 3 dni.")
        }
        None => format!(
            "{read}Zdieľania, čas pozerania a stĺpce sú do {until} Novšie dni dáva YouTube s oneskorením 2 až 3 dni."
        ),
    }
}

/// A number as a person reads it. One that was not given is a dash.
pub fn measured(measure: Measure, value: Option<i64>) -> String {
    match (measure, value) {
        (_, None) => "–".into(),
        (Measure::Minutes, Some(all)) if all >= 60 => {
            format!("{}\u{a0}h\u{a0}{}\u{a0}min", whole(all / 60), all % 60)
        }
        (Measure::Minutes, Some(all)) => format!("{all}\u{a0}min"),
        (_, Some(value)) => whole(value),
    }
}

/// Written as [`number`], also below zero.
pub fn whole(value: i64) -> String {
    let sign = if value < 0 { "-" } else { "" };
    format!("{sign}{}", number(usize::try_from(value.unsigned_abs()).unwrap_or(usize::MAX)))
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

/// The same of a time in UTC, as it is here.
pub fn when_of(utc: &str) -> String {
    let at = js_sys::Date::new(&utc.into());
    when(at.get_date(), at.get_month() + 1, at.get_hours(), at.get_minutes())
}

/// "Otvoriť na …"
pub const fn open(service: Service) -> &'static str {
    match service {
        Service::Instagram => "Otvoriť na Instagrame",
        Service::Facebook | Service::Facebook2 => "Otvoriť na Facebooku",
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
    fn a_planned_time_is_a_whole_sentence() {
        let at = |day, hour| jiff::civil::date(2026, 12, day).at(hour, 5, 0, 0);
        let told = goes_out(Service::Youtube, &moment(at(29, 19), 2026));
        assert_eq!(told.replace('\u{a0}', " "), "Vyjde v utorok 29. 12. o 19:05");
        let days = [
            "v pondelok",
            "v utorok",
            "v stredu",
            "vo štvrtok",
            "v piatok",
            "v sobotu",
            "v nedeľu",
        ];
        for (number, day) in days.into_iter().enumerate() {
            let told = moment(at(21 + number as i8, 9), 2026).replace('\u{a0}', " ");
            assert!(told.starts_with(day) && told.ends_with(". 12. o 9:05"), "{told}");
        }
        // In another year it is told which.
        assert!(moment(at(29, 19), 2025).contains("12.\u{a0}2026 o"));
        assert!(goes_out(Service::Tiktok, "v utorok").contains("aplikácie TikTok"));
        assert_eq!(time_of(at(29, 9)), "09:05");
    }

    #[test]
    fn a_plan_that_is_stopped_promises_nothing() {
        assert!(stopped(&Stop::Note, false).starts_with("Nič nevyjde. Po naplánovaní pribudla"));
        // It is still tried.
        assert!(!stopped(&Stop::NoVideo, true).contains("Nič nevyjde"));
        let told = was_for(jiff::civil::date(2026, 12, 29).at(19, 0, 0, 0), 2026);
        assert_eq!(told.replace('\u{a0}', " "), "Plán na utorok 29. 12. o 19:00");
    }

    #[test]
    fn a_plan_that_was_late_or_missed_says_so() {
        let at = |hour| jiff::civil::date(2026, 12, 29).at(hour, 0, 0, 0);
        let state = PlanState::Missed;
        let why = Some("Video sa zmenilo.".into());
        let mut plan = api::Plan {
            number: 1,
            at: at(19),
            who: "Jana".into(),
            state,
            why,
            stop: None,
            is_due: false,
            good_for: 0,
            late: None,
        };
        let told = missed(&plan, 2026);
        assert!(
            told.contains("nič sa nezverejnilo") && told.ends_with("Video sa zmenilo."),
            "{told}"
        );
        assert!(!was_planned(&plan, 2026).contains("neskôr"));
        plan.late = Some(at(20));
        assert!(was_planned(&plan, 2026).contains("neskôr, v\u{a0}utorok"));
    }

    #[test]
    fn only_what_the_public_does_not_see_is_told_before() {
        assert_eq!(before(Visibility::Public), None);
        assert!(before(Visibility::Private).unwrap().contains("súkromné"));
        assert!(before(Visibility::Unlisted).unwrap().contains("odkaz"));
    }

    #[test]
    fn the_channel_to_choose_has_a_name() {
        assert!(connect(Some("@nas-kanal")).contains("kanál @nas-kanal,"));
        assert!(connect(None).contains("kanál, na ktorý"));
    }

    #[test]
    fn a_number_that_was_not_given_is_a_dash_and_never_a_zero() {
        assert_eq!(measured(Measure::Shares, None), "–");
        assert_eq!(measured(Measure::Shares, Some(0)), "0");
        assert_eq!(measured(Measure::Minutes, Some(59)), "59\u{a0}min");
        assert_eq!(measured(Measure::Minutes, Some(125)), "2\u{a0}h\u{a0}5\u{a0}min");
        assert_eq!(whole(-1200), "-1\u{a0}200");
    }

    #[test]
    fn the_days_of_the_numbers_are_told() {
        let last = Some(jiff::civil::date(2026, 12, 26));
        let told = about_numbers(Span::Week, Some("29. 12. o 9:41"), last, None);
        assert!(!told.contains(".."), "a date has its own full stop");
        assert!(told.contains("20.\u{a0}12. až 26.\u{a0}12.") && told.contains("9:41"), "{told}");
        assert!(about_numbers(Span::All, None, last, None).contains("do 26.\u{a0}12."));
        assert!(about_numbers(Span::All, None, None, None).contains("s oneskorením"));
        // The video went out in the middle of the week, or after its last day.
        let since = |day| Some(jiff::civil::date(2026, 12, day));
        let told = about_numbers(Span::Week, None, last, since(24));
        assert!(told.contains("24.\u{a0}12. až 26.\u{a0}12."), "{told}");
        assert!(!about_numbers(Span::Week, None, last, since(28)).contains("až 26."));
    }

    #[test]
    fn a_video_of_another_channel_is_told_with_both_names() {
        let told = seen(&Seen::OtherChannel("A".into()), Some("B"), false).unwrap();
        assert!(told.contains("kanáli A") && told.contains("kanála B"), "{told}");
    }

    /// Google takes all permissions of the project away at once.
    #[test]
    fn taking_the_permission_away_may_end_more_than_the_comments() {
        assert!(COMMENTS_COULD.contains("aj zverejňovanie a štatistiky"), "{COMMENTS_COULD}");
        assert!(COMMENTS_COULD.contains("pripojiť znova"));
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
