//! The canvas's local time of day, for the time a feed's entry was written (canvas #45): "14:05", read from the
//! system's time zone without a crate for it.
//!
//! The zone is the one `TZ` names, as a file under `/usr/share/zoneinfo`, a path, or a POSIX rule such as
//! `CET-1CEST,M3.5.0,M10.5.0/3`; without `TZ`, the one `/etc/localtime` holds. A zone file is read as RFC 8536 lays it
//! out (TZif): its transitions, and past the last of them the POSIX rule at its end. It is read once, the first time a
//! time is shown ([`hh_mm`]); a zone that does not read is UTC, and the log says so.

use std::sync::OnceLock;

use bevy::log::warn;

/// Where the system keeps its zone files.
const ZONEINFO: &str = "/usr/share/zoneinfo";

/// The system's zone when `TZ` names none.
const LOCALTIME: &str = "/etc/localtime";

/// Seconds in a day.
const DAY: i64 = 86_400;

/// The first second of the year 0, in seconds since the Unix epoch: the earliest time the clock reckons with.
const EARLIEST: i64 = -62_167_219_200;

/// The first second of the year 10000, in seconds since the Unix epoch: every time the clock reckons with is before it.
const PAST_LATEST: i64 = 253_402_300_800;

/// The most bytes of a zone file the clock reads: the largest the system's zones take is some 3 KiB.
const MOST_ZONE_BYTES: u64 = 256 * 1024;

/// Whether `unix`, seconds since the Unix epoch, is a time of the years 0 to 9999, the times the clock reckons with: a
/// finite number from the first second of the year 0 to before the first of the year 10000.
pub fn in_range(unix: f64) -> bool {
    unix.is_finite() && unix >= EARLIEST as f64 && unix < PAST_LATEST as f64
}

/// The local time of day of `unix`, seconds since the Unix epoch, as hours and minutes, "HH:MM", in the zone of the
/// canvas's system. Any number is taken: one before the year 0, or past the year 9999, infinities included, is taken
/// as the first or the last second of that range, and one that is no number as the epoch, before any arithmetic, so
/// that nothing overflows.
pub fn hh_mm(unix: f64) -> String {
    let secs = clamped(unix);
    clock_of(secs + zone().offset(secs))
}

/// `unix` as whole seconds of the years 0 to 9999, rounded down: one outside them as the first or the last second of
/// that range, and one that is no number as 0.
fn clamped(unix: f64) -> i64 {
    if unix.is_nan() {
        return 0;
    }
    // INTENTIONAL: the bounds are whole seconds well inside what an f64 holds exactly, and the cast is in range.
    unix.floor()
        .clamp(EARLIEST as f64, (PAST_LATEST - 1) as f64) as i64
}

/// The time of day of `local`, seconds since the epoch in local time, as "HH:MM".
fn clock_of(local: i64) -> String {
    let of_day = local.rem_euclid(DAY);
    format!("{:02}:{:02}", of_day / 3_600, of_day % 3_600 / 60)
}

/// The system's zone, read once.
fn zone() -> &'static Zone {
    static ZONE: OnceLock<Zone> = OnceLock::new();
    ZONE.get_or_init(|| {
        let named = std::env::var("TZ").ok();
        Zone::named(named.as_deref()).unwrap_or_else(|why| {
            warn!("the canvas shows times of day in UTC: {why}");
            Zone::default()
        })
    })
}

/// A time zone: the offsets from UTC it has had, from when, and the rule it keeps after the last of them.
#[derive(Debug, Default, Clone, PartialEq)]
struct Zone {
    /// Each transition: from when, in seconds since the epoch, and the offset from UTC, in seconds east, it brings.
    transitions: Vec<(i64, i64)>,
    /// The offset before the first transition, or always when there is none and no rule.
    first: i64,
    /// The rule after the last transition, or always when there is none.
    rule: Option<Rule>,
}

impl Zone {
    /// The zone `TZ` names, `named`, or the system's when it names none.
    fn named(named: Option<&str>) -> Result<Self, String> {
        let Some(named) = named else {
            return Self::read(LOCALTIME);
        };
        let named = named.strip_prefix(':').unwrap_or(named);
        if named.is_empty() {
            return Ok(Self::default());
        }
        if named.starts_with('/') {
            return Self::read(named);
        }
        if !named.split('/').any(|part| part == "..") {
            let path = format!("{ZONEINFO}/{named}");
            if std::path::Path::new(&path).is_file() {
                return Self::read(&path);
            }
        }
        let rule = Rule::parse(named)
            .ok_or_else(|| format!("`TZ` names no zone the canvas reads: {named}"))?;
        Ok(Self {
            transitions: Vec::new(),
            first: rule.standard,
            rule: Some(rule),
        })
    }

    /// The zone the file at `path` holds: only a regular file, such as a link leads to, and only up to
    /// [`MOST_ZONE_BYTES`] of it, so that a device or a pipe that `TZ` names is never read, nor a file without end.
    fn read(path: &str) -> Result<Self, String> {
        use std::io::Read as _;
        let regular = |metadata: std::fs::Metadata| {
            if metadata.is_file() {
                Ok(())
            } else {
                Err(format!("{path} is no regular file"))
            }
        };
        // Looked at before it is opened, as opening a pipe waits for a writer.
        std::fs::metadata(path)
            .map_err(|error| format!("{path} does not read: {error}"))
            .and_then(regular)?;
        let file =
            std::fs::File::open(path).map_err(|error| format!("{path} does not read: {error}"))?;
        file.metadata()
            .map_err(|error| format!("{path} does not read: {error}"))
            .and_then(regular)?;
        let mut bytes = Vec::new();
        file.take(MOST_ZONE_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| format!("{path} does not read: {error}"))?;
        if bytes.len() as u64 > MOST_ZONE_BYTES {
            return Err(format!(
                "{path} holds more than the {MOST_ZONE_BYTES} bytes a zone file takes"
            ));
        }
        Self::of_tzif(&bytes).ok_or_else(|| format!("{path} is no zone file the canvas reads"))
    }

    /// The zone a TZif file of `bytes` holds: the block of 64-bit times of version 2 and later, and its rule; the
    /// 32-bit block of version 1.
    fn of_tzif(bytes: &[u8]) -> Option<Self> {
        let (version, counts, block) = header(bytes)?;
        if version == 0 {
            return Self::of_block(bytes.get(block..)?, &counts, 4).map(|(zone, _)| zone);
        }
        // Past the first block, which version 2 and later repeat with 64-bit times after a header of their own.
        let skip = block + counts.block_len(4);
        let (_, counts, second) = header(bytes.get(skip..)?)?;
        let rest = bytes.get(skip + second..)?;
        let (mut zone, used) = Self::of_block(rest, &counts, 8)?;
        let footer = rest.get(used..)?;
        let footer = std::str::from_utf8(footer).ok()?;
        let rule = footer.strip_prefix('\n')?.split('\n').next()?;
        if !rule.is_empty() {
            zone.rule = Some(Rule::parse(rule)?);
        }
        Some(zone)
    }

    /// The transitions and offsets of one data block, its times `size` bytes each, and how many bytes it took.
    fn of_block(block: &[u8], counts: &Counts, size: usize) -> Option<(Self, usize)> {
        let times = block.get(..counts.times * size)?;
        let kinds = block.get(counts.times * size..counts.times * (size + 1))?;
        let types_at = counts.times * (size + 1);
        let types = block.get(types_at..types_at + counts.types * 6)?;
        let offsets: Vec<i64> = types
            .as_chunks::<6>()
            .0
            .iter()
            .map(|[a, b, c, d, ..]| i64::from(i32::from_be_bytes([*a, *b, *c, *d])))
            .collect();
        let transitions = times
            .chunks_exact(size)
            .zip(kinds)
            .map(|(time, kind)| {
                let at = match size {
                    4 => i64::from(i32::from_be_bytes(time.try_into().ok()?)),
                    _ => i64::from_be_bytes(time.try_into().ok()?),
                };
                Some((at, *offsets.get(usize::from(*kind))?))
            })
            .collect::<Option<Vec<_>>>()?;
        let zone = Self {
            transitions,
            first: *offsets.first()?,
            rule: None,
        };
        Some((zone, counts.block_len(size)))
    }

    /// The offset from UTC, in seconds east, at `unix`, seconds since the epoch.
    fn offset(&self, unix: i64) -> i64 {
        match self.transitions.iter().rposition(|(at, _)| *at <= unix) {
            Some(last) if last + 1 < self.transitions.len() || self.rule.is_none() => {
                self.transitions[last].1
            }
            None if !self.transitions.is_empty() || self.rule.is_none() => self.first,
            _ => self
                .rule
                .as_ref()
                .map_or(self.first, |rule| rule.offset(unix)),
        }
    }
}

/// The counts a TZif header gives.
struct Counts {
    utc: usize,
    standard: usize,
    leaps: usize,
    times: usize,
    types: usize,
    chars: usize,
}

impl Counts {
    /// The bytes of the data block these counts describe, its times `size` bytes each.
    fn block_len(&self, size: usize) -> usize {
        self.times * (size + 1)
            + self.types * 6
            + self.chars
            + self.leaps * (size + 4)
            + self.standard
            + self.utc
    }
}

/// A TZif header at the start of `bytes`: its version, 0 for the first, its counts, and where its data block starts.
fn header(bytes: &[u8]) -> Option<(u8, Counts, usize)> {
    if bytes.get(..4)? != b"TZif" {
        return None;
    }
    let version = match *bytes.get(4)? {
        0 => 0,
        digit @ b'2'..=b'9' => digit - b'0',
        _ => return None,
    };
    let count = |index: usize| -> Option<usize> {
        let at = 20 + index * 4;
        let raw = bytes.get(at..at + 4)?;
        usize::try_from(u32::from_be_bytes(raw.try_into().ok()?)).ok()
    };
    let counts = Counts {
        utc: count(0)?,
        standard: count(1)?,
        leaps: count(2)?,
        times: count(3)?,
        types: count(4)?,
        chars: count(5)?,
    };
    Some((version, counts, 44))
}

/// A POSIX rule of a zone, as `TZ` or a zone file's end gives it: its standard offset, and its summer offset with
/// when summer time starts and ends, when it has one.
#[derive(Debug, Clone, PartialEq)]
struct Rule {
    /// The standard offset from UTC, in seconds east.
    standard: i64,
    /// Summer time: its offset, in seconds east, and the local times, standard then summer, at which it starts and
    /// ends.
    summer: Option<(i64, Change, Change)>,
}

/// A day of the year and a time on it at which a rule changes the offset.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Change {
    day: Day,
    /// Seconds after the day's midnight, from -167 to 167 hours.
    time: i64,
}

/// A day of the year as a POSIX rule names it.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Day {
    /// `Jn`: 1 to 365, February 29 never counted.
    Julian(i64),
    /// `n`: 0 to 365, February 29 counted.
    Zero(i64),
    /// `Mm.w.d`: day `d`, 0 for Sunday, of week `w`, 1 to 5, 5 for the last, of month `m`.
    Month(i64, i64, i64),
}

impl Rule {
    /// The rule `text` says, such as `EST5EDT,M3.2.0,M11.1.0`; none for one that does not read.
    fn parse(text: &str) -> Option<Self> {
        let mut rest = text;
        name(&mut rest)?;
        let standard = -hours(&mut rest)?;
        if rest.is_empty() {
            return Some(Self {
                standard,
                summer: None,
            });
        }
        name(&mut rest)?;
        let summer = if rest.starts_with(',') || rest.is_empty() {
            standard + 3_600
        } else {
            -hours(&mut rest)?
        };
        // A summer name without its rule: the rule of the United States, as POSIX leaves it to the system.
        let rules = if rest.is_empty() {
            ",M3.2.0,M11.1.0"
        } else {
            rest
        };
        let mut rules = rules.strip_prefix(',')?.split(',');
        let start = change(rules.next()?)?;
        let end = change(rules.next()?)?;
        if rules.next().is_some() {
            return None;
        }
        Some(Self {
            standard,
            summer: Some((summer, start, end)),
        })
    }

    /// The offset the rule gives at `unix`, seconds since the epoch.
    fn offset(&self, unix: i64) -> i64 {
        let Some((summer, start, end)) = self.summer else {
            return self.standard;
        };
        let year = civil(div(unix + self.standard, DAY)).0;
        // Each year's change, from local time to UTC: summer starts in standard time and ends in summer time.
        let starts = |year| day_of(start.day, year) * DAY + start.time - self.standard;
        let ends = |year| day_of(end.day, year) * DAY + end.time - summer;
        let in_summer = |year| {
            let (from, to) = (starts(year), ends(year));
            if from < to {
                (from..to).contains(&unix)
            } else {
                !(to..from).contains(&unix)
            }
        };
        // A time near the turn of the year may fall in the summer of the year before or after, in its own reckoning.
        if in_summer(year) {
            summer
        } else {
            self.standard
        }
    }
}

/// Reads a zone's name, three or more letters or anything between `<` and `>`, off the front of `rest`.
fn name(rest: &mut &str) -> Option<()> {
    if let Some(quoted) = rest.strip_prefix('<') {
        let (_, after) = quoted.split_once('>')?;
        *rest = after;
        return Some(());
    }
    let letters = rest
        .find(|c: char| !c.is_ascii_alphabetic())
        .unwrap_or(rest.len());
    if letters < 3 {
        return None;
    }
    *rest = &rest[letters..];
    Some(())
}

/// Reads `[+-]hh[:mm[:ss]]` off the front of `rest`, as seconds, positive west of Greenwich as POSIX counts them.
fn hours(rest: &mut &str) -> Option<i64> {
    let sign = match rest.chars().next()? {
        '-' => -1,
        '+' => 1,
        _ => 1,
    };
    let unsigned = rest.strip_prefix(['+', '-']).unwrap_or(rest);
    let end = unsigned
        .find(|c: char| !c.is_ascii_digit() && c != ':')
        .unwrap_or(unsigned.len());
    let mut parts = unsigned[..end].split(':');
    let hours: i64 = parts.next()?.parse().ok()?;
    let minutes: i64 = parts.next().map_or(Some(0), |part| part.parse().ok())?;
    let seconds: i64 = parts.next().map_or(Some(0), |part| part.parse().ok())?;
    if parts.next().is_some() || hours > 167 || minutes > 59 || seconds > 59 {
        return None;
    }
    *rest = &unsigned[end..];
    Some(sign * (hours * 3_600 + minutes * 60 + seconds))
}

/// A change of a rule, `date[/time]`, the time 02:00 when not given.
fn change(text: &str) -> Option<Change> {
    let (date, time) = match text.split_once('/') {
        Some((date, time)) => {
            let mut rest = time;
            let seconds = hours(&mut rest)?;
            if !rest.is_empty() {
                return None;
            }
            (date, seconds)
        }
        None => (text, 7_200),
    };
    let day = if let Some(month) = date.strip_prefix('M') {
        let mut parts = month.split('.').map(str::parse::<i64>);
        let (m, w, d) = (
            parts.next()?.ok()?,
            parts.next()?.ok()?,
            parts.next()?.ok()?,
        );
        if parts.next().is_some()
            || !(1..=12).contains(&m)
            || !(1..=5).contains(&w)
            || !(0..=6).contains(&d)
        {
            return None;
        }
        Day::Month(m, w, d)
    } else if let Some(julian) = date.strip_prefix('J') {
        let n = julian.parse().ok()?;
        (1..=365).contains(&n).then_some(Day::Julian(n))?
    } else {
        let n = date.parse().ok()?;
        (0..=365).contains(&n).then_some(Day::Zero(n))?
    };
    Some(Change { day, time })
}

/// The day `day` of `year`, in days since the epoch.
fn day_of(day: Day, year: i64) -> i64 {
    let first = days(year, 1, 1);
    match day {
        Day::Julian(n) => first + n - 1 + i64::from(leap(year) && n >= 60),
        Day::Zero(n) => first + n,
        Day::Month(month, week, weekday) => {
            let start = days(year, month, 1);
            // 1970-01-01, day 0, was a Thursday.
            let first_weekday = (start + 4).rem_euclid(7);
            let mut day = start + (weekday - first_weekday).rem_euclid(7) + (week - 1) * 7;
            let next = if month == 12 {
                days(year + 1, 1, 1)
            } else {
                days(year, month + 1, 1)
            };
            while day >= next {
                day -= 7;
            }
            day
        }
    }
}

/// Whether `year` has a February 29.
fn leap(year: i64) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

/// `a` divided by `b`, rounded down.
fn div(a: i64, b: i64) -> i64 {
    a.div_euclid(b)
}

/// Days since the epoch of the date `year`-`month`-`day`, in the proleptic Gregorian calendar.
fn days(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = div(year, 400);
    let of_era = year - era * 400;
    let of_year = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let of_era_days = of_era * 365 + of_era / 4 - of_era / 100 + of_year;
    era * 146_097 + of_era_days - 719_468
}

/// The date, year, month and day, of `day`, days since the epoch.
fn civil(day: i64) -> (i64, i64, i64) {
    let day = day + 719_468;
    let era = div(day, 146_097);
    let of_era = day - era * 146_097;
    let year_of_era = (of_era - of_era / 1_460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * of_year + 2) / 153;
    let day_of_month = of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day_of_month)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Seconds since the epoch of a UTC date and time.
    fn utc(year: i64, month: i64, day: i64, hour: i64, minute: i64) -> i64 {
        days(year, month, day) * DAY + hour * 3_600 + minute * 60
    }

    #[test]
    fn dates_count_from_the_epoch_both_ways() {
        assert_eq!(days(1970, 1, 1), 0);
        assert_eq!(days(2000, 3, 1), 11_017);
        assert_eq!(days(1969, 12, 31), -1);
        for day in [-800_000, -1, 0, 59, 10_956, 20_000, 2_932_896] {
            let (year, month, of_month) = civil(day);
            assert_eq!(days(year, month, of_month), day);
        }
        assert_eq!(civil(days(2024, 2, 29)), (2024, 2, 29));
        assert!(leap(2000) && leap(2024) && !leap(1900) && !leap(2023));
    }

    #[test]
    fn any_number_is_a_time_of_day_without_overflow_clamped_to_the_years_0_to_9999() {
        for unix in [
            f64::NAN,
            -f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::MAX,
            f64::MIN,
            f64::MIN_POSITIVE,
            -0.0,
            1e300,
            -1e300,
            9.3e18,
            -9.3e18,
            i64::MAX as f64,
            i64::MIN as f64,
            EARLIEST as f64 - 0.5,
            PAST_LATEST as f64,
            1_765_400_031.25,
        ] {
            let shown = hh_mm(unix);
            assert_eq!(shown.len(), 5, "{unix}: {shown}");
            assert!(in_range(clamped(unix) as f64), "{unix}");
        }
        assert_eq!(clamped(f64::NAN), 0);
        assert_eq!(clamped(1e300), PAST_LATEST - 1);
        assert_eq!(clamped(f64::NEG_INFINITY), EARLIEST);
        assert_eq!(clamped(-0.5), -1);
        assert_eq!(civil(div(EARLIEST, DAY)), (0, 1, 1));
        assert_eq!(civil(div(PAST_LATEST, DAY)), (10_000, 1, 1));
        // The zone's rule reckons the year of each end, with every offset a zone may give.
        for rule in [
            "AEST-10AEDT,M10.1.0,M4.1.0/3",
            "XST167XDT-167,J365/167,0/-167",
        ] {
            let rule = Rule::parse(rule).unwrap();
            for unix in [EARLIEST, PAST_LATEST - 1] {
                let offset = rule.offset(unix);
                assert!(offset.abs() <= 167 * 3_600, "{offset}");
            }
        }
        assert!(in_range(EARLIEST as f64) && in_range(PAST_LATEST as f64 - 0.001));
        for out in [
            f64::NAN,
            f64::INFINITY,
            EARLIEST as f64 - 1.0,
            PAST_LATEST as f64,
            9.3e18,
        ] {
            assert!(!in_range(out), "{out}");
        }
    }

    #[test]
    fn a_zone_file_is_read_only_when_it_is_a_regular_file_and_only_up_to_its_cap() {
        let dir = crate::control::tests::TestDir::new("clock-zone-files");
        let rule = "CET-1CEST,M3.5.0,M10.5.0/3";
        let zone = dir.join("Berlin");
        std::fs::write(&zone, tzif(&[], &[3_600], rule)).unwrap();
        let path = |path: &std::path::Path| path.to_str().unwrap().to_owned();
        assert_eq!(Zone::read(&path(&zone)).unwrap().offset(0), 3_600);
        let named = Zone::named(Some(&format!(":{}", path(&zone)))).unwrap();
        assert_eq!(named.offset(0), 3_600, "a path, `:` before it");
        // A file past the cap, read only up to it.
        let mut big = tzif(&[], &[3_600], rule);
        big.resize(usize::try_from(MOST_ZONE_BYTES).unwrap() + 1, b'\n');
        let huge = dir.join("huge");
        std::fs::write(&huge, big).unwrap();
        let refused = Zone::read(&path(&huge)).unwrap_err();
        assert!(refused.contains("more than"), "{refused}");
        // A directory, a device without end and a pipe without a writer: none is read, nor waited for.
        let fifo = dir.join("fifo");
        let made = std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap();
        assert!(made.success());
        for odd in [dir.to_path_buf(), "/dev/zero".into(), fifo] {
            let refused = Zone::read(&path(&odd)).unwrap_err();
            assert!(
                refused.contains("no regular file"),
                "{}: {refused}",
                odd.display()
            );
            assert!(Zone::named(Some(&path(&odd))).is_err());
        }
        assert!(Zone::read(&path(&dir.join("missing"))).is_err());
    }

    #[test]
    fn a_time_of_day_is_hours_and_minutes_of_the_local_time() {
        assert_eq!(clock_of(utc(2026, 12, 12, 9, 5) + 59), "09:05");
        assert_eq!(clock_of(-60), "23:59");
        assert_eq!(clock_of(0), "00:00");
    }

    #[test]
    fn a_posix_rule_gives_summer_time_between_its_changes() {
        let berlin = Rule::parse("CET-1CEST,M3.5.0,M10.5.0/3").unwrap();
        assert_eq!(berlin.standard, 3_600);
        // Summer 2026 runs from March 29 01:00 UTC to October 25 01:00 UTC.
        assert_eq!(berlin.offset(utc(2026, 3, 29, 0, 59)), 3_600);
        assert_eq!(berlin.offset(utc(2026, 3, 29, 1, 0)), 7_200);
        assert_eq!(berlin.offset(utc(2026, 10, 25, 0, 59)), 7_200);
        assert_eq!(berlin.offset(utc(2026, 10, 25, 1, 0)), 3_600);
        assert_eq!(berlin.offset(utc(2026, 12, 12, 12, 0)), 3_600);

        let new_york = Rule::parse("EST5EDT,M3.2.0,M11.1.0").unwrap();
        assert_eq!(new_york.offset(utc(2026, 3, 8, 6, 59)), -18_000);
        assert_eq!(new_york.offset(utc(2026, 3, 8, 7, 0)), -14_400);
        assert_eq!(new_york.offset(utc(2026, 11, 1, 5, 59)), -14_400);
        assert_eq!(new_york.offset(utc(2026, 11, 1, 6, 0)), -18_000);

        // The south: summer spans the turn of the year.
        let sydney = Rule::parse("AEST-10AEDT,M10.1.0,M4.1.0/3").unwrap();
        assert_eq!(sydney.offset(utc(2026, 1, 15, 0, 0)), 39_600);
        assert_eq!(sydney.offset(utc(2026, 6, 15, 0, 0)), 36_000);
        assert_eq!(sydney.offset(utc(2026, 12, 15, 0, 0)), 39_600);

        let quoted = Rule::parse("<+0530>-5:30").unwrap();
        assert_eq!(quoted.offset(0), 19_800);
        assert_eq!(Rule::parse("UTC0").unwrap().offset(0), 0);
        let julian = Rule::parse("XST3XDT,J60/0,300").unwrap();
        assert_eq!(julian.offset(utc(2026, 3, 1, 4, 0)), -7_200);
        assert_eq!(julian.offset(utc(2026, 2, 28, 4, 0)), -10_800);
        for wrong in [
            "",
            "X5",
            "EST",
            "EST5EDT,M13.1.0,M11.1.0",
            "EST5EDT,M3.2.0",
            "EST5EDT,M3.2.0,M11.1.0,J1",
        ] {
            assert_eq!(Rule::parse(wrong), None, "{wrong}");
        }
    }

    /// A zone file of version 2: one transition each way, and `rule` at its end.
    fn tzif(transitions: &[(i64, u8)], offsets: &[i32], rule: &str) -> Vec<u8> {
        let header = |times: usize, types: usize, version: u8| {
            let mut bytes = b"TZif".to_vec();
            bytes.push(version);
            bytes.extend([0; 15]);
            for count in [0, 0, 0, times, types, 4] {
                bytes.extend(u32::try_from(count).unwrap().to_be_bytes());
            }
            bytes
        };
        let block = |size: usize| {
            let mut bytes = Vec::new();
            for (at, _) in transitions {
                match size {
                    4 => bytes.extend(i32::try_from(*at).unwrap().to_be_bytes()),
                    _ => bytes.extend(at.to_be_bytes()),
                }
            }
            bytes.extend(transitions.iter().map(|(_, kind)| *kind));
            for (index, offset) in offsets.iter().enumerate() {
                bytes.extend(offset.to_be_bytes());
                bytes.extend([u8::from(index > 0), 0]);
            }
            bytes.extend(b"ABC\0");
            bytes
        };
        let mut bytes = header(transitions.len(), offsets.len(), b'2');
        bytes.extend(block(4));
        bytes.extend(header(transitions.len(), offsets.len(), b'2'));
        bytes.extend(block(8));
        bytes.extend(format!("\n{rule}\n").bytes());
        bytes
    }

    #[test]
    fn a_zone_file_gives_its_transitions_and_its_rule_after_the_last() {
        let summer = utc(2007, 3, 25, 1, 0);
        let winter = utc(2007, 10, 28, 1, 0);
        let bytes = tzif(
            &[(summer, 1), (winter, 0)],
            &[3_600, 7_200],
            "CET-1CEST,M3.5.0,M10.5.0/3",
        );
        let zone = Zone::of_tzif(&bytes).unwrap();
        assert_eq!(
            zone.offset(summer - 1),
            3_600,
            "before the first transition"
        );
        assert_eq!(zone.offset(summer), 7_200);
        assert_eq!(zone.offset(winter - 1), 7_200);
        assert_eq!(
            zone.offset(winter),
            3_600,
            "the last transition, and its rule after it"
        );
        assert_eq!(zone.offset(utc(2026, 7, 1, 0, 0)), 7_200, "by the rule");
        assert_eq!(zone.offset(utc(2026, 12, 12, 0, 0)), 3_600);
        // A zone with no transitions and no rule keeps its one offset.
        let fixed = Zone::of_tzif(&tzif(&[], &[-10_800], "")).unwrap();
        assert_eq!(fixed.offset(utc(2026, 7, 1, 0, 0)), -10_800);
        assert_eq!(Zone::of_tzif(b"TZif2 not a zone"), None);
        assert_eq!(Zone::of_tzif(b"not a zone file at all, not at all"), None);
        assert_eq!(Zone::named(Some("")).unwrap(), Zone::default());
        assert_eq!(Zone::named(Some("UTC0")).unwrap().offset(0), 0);
        assert!(Zone::named(Some("not a zone")).is_err());
    }
}
