//! The two other calendars of the Maldives: the Hijri one, and the nakaiy, the 27 spans of 13 or
//! 14 days that name the weather, the fishing and the planting.

use chrono::{Datelike, Duration, NaiveDate};

/// A day in the Hijri calendar.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hijri {
    pub day: i64,
    /// 0 = Muharram; `HIJRI_MONTHS` has the names
    pub month: usize,
    pub year: i32,
}

pub const HIJRI_MONTHS: [&str; 12] = [
    "Muharram", "Safar", "Rabi al-Awwal", "Rabi al-Thani", "Jumada al-Ula", "Jumada al-Thani", "Rajab", "Shaban", "Ramadan", "Shawwal", "Dhu al-Qada", "Dhu al-Hijja",
];

pub const HIJRI_ARABIC: [&str; 12] = ["محرم", "صفر", "ربيع الأول", "ربيع الآخر", "جمادى الأولى", "جمادى الآخرة", "رجب", "شعبان", "رمضان", "شوال", "ذو القعدة", "ذو الحجة"];

/// Umm al-Qura, a year each from 1400: bit 0 is Muharram, a set bit is a month of 30 days (else
/// 29). From ICU's table.
const LONG_MONTHS: [u16; 101] = [
    0xaa5, 0xa4b, 0x497, 0x937, 0x2b6, 0x975, 0xd69, 0xd52, 0xc95, 0x92b, 0x25b, 0x4db,
    0x9d5, 0x5d2, 0xda5, 0xd4a, 0xa95, 0x54d, 0xaad, 0x3aa, 0xbd2, 0xbc4, 0xb89, 0xa95,
    0x52d, 0x5ad, 0xb6a, 0x6d4, 0xdc9, 0xd92, 0xaa6, 0x956, 0x2ae, 0x56d, 0x36a, 0xb55,
    0xaaa, 0x94d, 0x49d, 0x95d, 0x2ba, 0x5b5, 0x5aa, 0xd55, 0xa9a, 0x92e, 0x26e, 0x55d,
    0xada, 0x6d4, 0x6a5, 0xb27, 0xa4d, 0x4ad, 0x56d, 0xb5a, 0x754, 0xf49, 0xe92, 0xd26,
    0xa56, 0x356, 0x6b5, 0xbaa, 0xb92, 0xb25, 0x68b, 0xa9b, 0x55a, 0xada, 0x5b4, 0xda9,
    0xb52, 0xa9a, 0x536, 0x276, 0x575, 0xaf2, 0x6d4, 0x6a9, 0x555, 0x2ad, 0x4bd, 0x9ba,
    0x574, 0xb69, 0xb52, 0xa95, 0x52d, 0xa5d, 0x4da, 0xad9, 0x6b2, 0xe95, 0xe2a, 0xc96,
    0x92e, 0xaad, 0x56a, 0xd65, 0xd4a,
];
const FIRST_YEAR: i32 = 1400;

/// 1 Muharram 1400.
fn epoch() -> NaiveDate {
    NaiveDate::from_ymd_opt(1979, 11, 21).unwrap()
}

/// The Hijri date of a day; None outside the years there's a table for (1979 to 2077). `shift`:
/// how many days later than the table its months start (`PanelsConfig::hijri_shift`).
pub fn hijri(d: NaiveDate, shift: i64) -> Option<Hijri> {
    let mut left = (d - epoch()).num_days() - shift;
    if left < 0 {
        return None;
    }
    for (year, long) in (FIRST_YEAR..).zip(LONG_MONTHS) {
        for month in 0..12 {
            let len = 29 + ((long >> month) & 1) as i64;
            if left < len {
                return Some(Hijri { day: left + 1, month, year });
            }
            left -= len;
        }
    }
    None
}

/// The Hijri month a day is in: its first day and how many it has.
pub fn hijri_month(d: NaiveDate, shift: i64) -> Option<(NaiveDate, i64)> {
    let first = d - Duration::days(hijri(d, shift)?.day - 1);
    // the table's last month has 30 days or it wouldn't be the last: no 30th means 29
    let len = if hijri(first + Duration::days(29), shift).is_some_and(|h| h.day == 30) { 30 } else { 29 };
    Some((first, len))
}

/// The same day `n` Hijri months on, or the last one that month has.
pub fn add_hijri_months(d: NaiveDate, n: i32, shift: i64) -> Option<NaiveDate> {
    let day = hijri(d, shift)?.day;
    let (mut first, mut len) = hijri_month(d, shift)?;
    for _ in 0..n.unsigned_abs() {
        (first, len) = hijri_month(first + Duration::days(if n > 0 { len } else { -1 }), shift)?;
    }
    Some(first + Duration::days(day.min(len) - 1))
}

/// How strong the wind usually is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Wind {
    Light,
    Moderate,
    Strong,
}

pub struct Nakaiy {
    pub name: &'static str,
    pub dhivehi: &'static str,
    /// The month and day it starts on.
    pub from: (u32, u32),
    pub wind: Wind,
    /// What to expect, on two lines.
    pub expect: [&'static str; 2],
}

/// Iruvai, the north-east monsoon, then Hulhangu, the south-west one.
pub const NAKAIY: [Nakaiy; 27] = [
    Nakaiy { name: "Mula", dhivehi: "މުލަ", from: (12, 10), wind: Wind::Strong, expect: ["Strong winds and rough seas.", "Good fishing in the north."] },
    Nakaiy { name: "Furahalha", dhivehi: "ފުރަހަޅަ", from: (12, 23), wind: Wind::Strong, expect: ["Strong north-easterly winds, rough seas.", "Good fishing in the north."] },
    Nakaiy { name: "Uthurahalha", dhivehi: "އުތުރުހަޅަ", from: (1, 6), wind: Wind::Strong, expect: ["Clear skies.", "Strong winds and rough seas."] },
    Nakaiy { name: "Huvan", dhivehi: "ހުވަން", from: (1, 19), wind: Wind::Light, expect: ["Calm seas and blue skies.", "Good fishing in the east."] },
    Nakaiy { name: "Dhinasha", dhivehi: "ދިނަށަ", from: (2, 1), wind: Wind::Moderate, expect: ["North-easterly winds, moderate seas.", "Plenty of sun."] },
    Nakaiy { name: "Hiyaviha", dhivehi: "ހިޔަވިހާ", from: (2, 14), wind: Wind::Light, expect: ["Calm seas.", "Hot days and nights."] },
    Nakaiy { name: "Furabadhuruva", dhivehi: "ފުރަބަދުރުވަ", from: (2, 27), wind: Wind::Moderate, expect: ["Short, sharp bursts of thunder and lightning.", ""] },
    Nakaiy { name: "Fasbadhuruva", dhivehi: "ފަސްބަދުރުވަ", from: (3, 12), wind: Wind::Light, expect: ["Usually clear skies.", "Much thunder means a good yam harvest."] },
    Nakaiy { name: "Reyva", dhivehi: "ރޭވަ", from: (3, 26), wind: Wind::Light, expect: ["Few storms, but they can be severe.", "Good fishing in the north."] },
    Nakaiy { name: "Assidha", dhivehi: "އައްސިދަ", from: (4, 8), wind: Wind::Moderate, expect: ["Begins with a storm, then hot and dry.", "Poor fishing. Time to plant millet and trees."] },
    Nakaiy { name: "Burunu", dhivehi: "ބުރުނު", from: (4, 22), wind: Wind::Strong, expect: ["A storm and strong winds, then calm.", "Fields are cleared and seeds sown."] },
    Nakaiy { name: "Kethi", dhivehi: "ކެތި", from: (5, 6), wind: Wind::Moderate, expect: ["Dark clouds and frequent rain.", "Sowing goes on."] },
    Nakaiy { name: "Roanu", dhivehi: "ރޯނު", from: (5, 20), wind: Wind::Strong, expect: ["Storms and strong winds.", "Rough seas."] },
    Nakaiy { name: "Miyaheli", dhivehi: "މިއަހެލި", from: (6, 3), wind: Wind::Strong, expect: ["Storms and rough seas.", "Strong westerly winds."] },
    Nakaiy { name: "Adha", dhivehi: "އަދަ", from: (6, 17), wind: Wind::Moderate, expect: ["South-westerly winds and light rain.", "Schools of fish."] },
    Nakaiy { name: "Funoas", dhivehi: "ފުނޯސް", from: (7, 1), wind: Wind::Strong, expect: ["Storms and rough seas.", "Sudden gales."] },
    Nakaiy { name: "Fus", dhivehi: "ފުސް", from: (7, 15), wind: Wind::Moderate, expect: ["Wet and overcast.", "Good fishing."] },
    Nakaiy { name: "Ahuliha", dhivehi: "އަހުލިހަ", from: (7, 29), wind: Wind::Moderate, expect: ["Fewer storms, calmer days.", "Time to harvest grain."] },
    Nakaiy { name: "Maa", dhivehi: "މާ", from: (8, 11), wind: Wind::Light, expect: ["Generally calm.", "The harvest goes on."] },
    Nakaiy { name: "Fura", dhivehi: "ފުރަ", from: (8, 24), wind: Wind::Light, expect: ["Usually dry, with isolated showers.", "Light north-westerly winds."] },
    Nakaiy { name: "Uthura", dhivehi: "އުތުރަ", from: (9, 7), wind: Wind::Strong, expect: ["Strong north-westerly winds.", "Isolated showers."] },
    Nakaiy { name: "Atha", dhivehi: "އަތަ", from: (9, 21), wind: Wind::Light, expect: ["Clear and calm.", "Isolated showers."] },
    Nakaiy { name: "Hitha", dhivehi: "ހިތަ", from: (10, 4), wind: Wind::Light, expect: ["Light winds.", "Isolated showers."] },
    Nakaiy { name: "Hey", dhivehi: "ހެއި", from: (10, 18), wind: Wind::Strong, expect: ["Strong winds from all directions.", "Excellent fishing, large tuna."] },
    Nakaiy { name: "Viha", dhivehi: "ވިހާ", from: (11, 1), wind: Wind::Light, expect: ["Calm days.", "Good fishing."] },
    Nakaiy { name: "Nora", dhivehi: "ނޮރަ", from: (11, 14), wind: Wind::Light, expect: ["Light winds, some sun showers.", "Unsettled currents."] },
    Nakaiy { name: "Dhosha", dhivehi: "ދޮށަ", from: (11, 27), wind: Wind::Light, expect: ["Light north-easterly winds.", "Good fishing."] },
];

/// The nakaiy a day is in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Span {
    /// into `NAKAIY`
    pub i: usize,
    pub first: NaiveDate,
    pub len: i64,
}

impl Span {
    /// In Iruvai, the north-east monsoon (else Hulhangu).
    pub fn iruvai(&self) -> bool {
        self.i < 9
    }
    /// Which of its days this is, from 1.
    pub fn day(&self, d: NaiveDate) -> i64 {
        (d - self.first).num_days() + 1
    }
}

pub fn nakaiy(d: NaiveDate) -> Span {
    let start = |y: i32, i: usize| NaiveDate::from_ymd_opt(y, NAKAIY[i].from.0, NAKAIY[i].from.1).unwrap();
    // the last one to start by then: this year's, or last year's in the first days of January
    let (first, i) = (0..27).flat_map(|i| [(start(d.year() - 1, i), i), (start(d.year(), i), i)]).filter(|(s, _)| *s <= d).max().unwrap();
    let next = start(first.year(), (i + 1) % 27);
    let next = if next > first { next } else { start(first.year() + 1, (i + 1) % 27) };
    Span { i, first, len: (next - first).num_days() }
}

/// The same day of the nakaiy after (or before) this one, or the last one it has.
pub fn next_nakaiy(d: NaiveDate, back: bool) -> NaiveDate {
    let s = nakaiy(d);
    let to = nakaiy(if back { s.first - Duration::days(1) } else { s.first + Duration::days(s.len) });
    to.first + Duration::days(s.day(d).min(to.len) - 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ymd(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    #[test]
    fn hijri_dates_are_the_known_ones() {
        let h = |d, month, year| Some(Hijri { day: d, month, year });
        assert_eq!(hijri(ymd(2026, 2, 18), 0), h(1, 8, 1447), "Ramadan 1447, as the Maldives announced it");
        assert_eq!(hijri(ymd(2025, 3, 30), 0), h(1, 9, 1446), "Eid al-Fitr 1446, as the Maldives announced it");
        assert_eq!(hijri(ymd(2026, 12, 23), 0), h(14, 6, 1448));
        assert_eq!(hijri(ymd(2026, 2, 18), 1), h(29, 7, 1447), "the moon seen a day later: still Shaban");
        assert_eq!(hijri(ymd(2026, 2, 17), -1), h(1, 8, 1447), "and a day earlier");
        assert_eq!(hijri(epoch(), 0), h(1, 0, 1400));
        assert_eq!(hijri(epoch() - Duration::days(1), 0), None);
        // the table's last day, and the one after
        let last = ymd(2077, 11, 16);
        assert_eq!(hijri(last, 0).map(|h| (h.month, h.year)), Some((11, 1500)));
        assert_eq!(hijri(last + Duration::days(1), 0), None);
    }

    #[test]
    fn hijri_months_follow_each_other() {
        let d = ymd(2026, 12, 23);
        assert_eq!(hijri_month(d, 0), Some((ymd(2026, 12, 10), 30)));
        assert_eq!(hijri_month(d, 1), Some((ymd(2026, 12, 11), 30)));
        assert_eq!(add_hijri_months(d, 2, 0), Some(ymd(2027, 2, 21)), "14 Ramadan");
        assert_eq!(add_hijri_months(d, -12, 0).and_then(|d| hijri(d, 0)), Some(Hijri { day: 14, month: 6, year: 1447 }));
        // 30 Rajab, then Ramadan's 29 days
        assert_eq!(add_hijri_months(ymd(2027, 1, 8), 2, 0), Some(ymd(2027, 3, 8)));
        assert_eq!(add_hijri_months(ymd(1979, 12, 1), -1, 0), None);
        // the last month in the table, and none after it
        let last = ymd(2077, 11, 16);
        let (first, len) = hijri_month(last, 0).unwrap();
        assert_eq!(first + Duration::days(len - 1), last);
        assert_eq!(add_hijri_months(last, 1, 0), None);
    }

    #[test]
    fn nakaiy_fill_the_year() {
        for y in [2026, 2027, 2028] {
            let mut d = ymd(y, 12, 10);
            for i in 0..27 {
                let s = nakaiy(d);
                assert_eq!((s.i, s.first, s.day(d)), (i, d, 1), "{}", NAKAIY[i].name);
                // 29 February makes Furabadhuruva a day longer
                let leap = i == 6 && d.leap_year();
                assert!(if leap { s.len == 14 } else { s.len == 13 || s.len == 14 }, "{}: {}", NAKAIY[i].name, s.len);
                assert_eq!(nakaiy(d + Duration::days(s.len - 1)), s, "its last day");
                d += Duration::days(s.len);
            }
            assert_eq!(d, ymd(y + 1, 12, 10));
        }
        let s = nakaiy(ymd(2027, 1, 5));
        assert_eq!((NAKAIY[s.i].name, s.first, s.day(ymd(2027, 1, 5))), ("Furahalha", ymd(2026, 12, 23), 14));
        assert_eq!(next_nakaiy(ymd(2027, 1, 5), false), ymd(2027, 1, 18), "14 of 14, then 13 of 13");
        assert_eq!(next_nakaiy(ymd(2026, 12, 23), true), ymd(2026, 12, 10));
        for n in &NAKAIY {
            assert!(n.dhivehi.chars().all(|c| ('\u{780}'..='\u{7b1}').contains(&c)), "{}", n.name);
            assert!(n.expect.iter().all(|t| t.chars().count() <= 47) && !n.expect[0].is_empty(), "{} fits the panel", n.name);
        }
        assert!(nakaiy(ymd(2027, 4, 7)).iruvai() && !nakaiy(ymd(2027, 4, 8)).iruvai());
    }
}
