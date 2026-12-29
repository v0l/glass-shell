use jiff::Zoned;

pub fn clock_text(format: &str, now: &Zoned) -> String {
    jiff::fmt::strtime::format(format, now).unwrap_or_else(|e| e.to_string())
}

pub fn clock_wait_ms(format: &str, now: &Zoned) -> u64 {
    let millis = u64::try_from(now.millisecond()).unwrap_or(0);
    let to_second = 1000 - millis.min(999);
    let at = |second: i8| {
        now.with()
            .second(second)
            .build()
            .map(|t| clock_text(format, &t))
    };
    match (at(0), at(59)) {
        (Ok(a), Ok(b)) if a == b => {
            let left = 59 - u64::try_from(now.second()).unwrap_or(0).min(59);
            left * 1000 + to_second
        }
        _ => to_second,
    }
}
