//! Offline utility tools: calculator, unit conversion and the world clock.

use chrono::{Local, Offset, Utc};
use serde_json::{json, Value};

use super::calc::{evaluate, format_number};
use super::{arg_str, schema, Registry, Tool};
use crate::permissions::Risk;

pub fn register(registry: &mut Registry) {
    registry.add(
        Tool::new("calculate",
            "Evaluate an arithmetic expression exactly (use this instead of mental math). \
             Supports + - * / // % ** ( ), percentages like '15% of 200', \
             sqrt, log, sin/cos/tan (degrees), factorial, pi, e.",
            schema(json!({"expression": {"type": "string", "description": "e.g. (3+4)*2"}}), &["expression"]),
            Risk::Read,
            |a| async move {
                let expression = arg_str(&a, "expression").trim().to_string();
                let value = evaluate(&expression).map_err(|e| format!("cannot evaluate {expression:?}: {e}"))?;
                Ok(format!("{expression} = {}", format_number(value)))
            })
            .with_summary(|a| format!("حساب {}", arg_str(a, "expression")))
            .tags(&["utility"]),
    );
    registry.add(
        Tool::new("convert_units",
            "Convert between units of length, mass, volume, area, speed, time, data size \
             and temperature (c/f/k). Units may be English or Arabic names or symbols.",
            schema(json!({
                "value": {"type": "number"},
                "from_unit": {"type": "string", "description": "e.g. km, lb, f, GB"},
                "to_unit": {"type": "string", "description": "e.g. mi, kg, c, MB"},
            }), &["value", "from_unit", "to_unit"]),
            Risk::Read,
            |a| async move {
                let value = number_arg(&a["value"]).ok_or("value must be a number")?;
                let (from, to) = (arg_str(&a, "from_unit"), arg_str(&a, "to_unit"));
                let result = units::convert(value, &from, &to)?;
                let rounded = (result * 1e6).round() / 1e6;
                Ok(format!("{} {from} = {} {to}", format_number(value), format_number(rounded)))
            })
            .with_summary(|a| format!("تحويل {} {} إلى {}", arg_str(a, "value"), arg_str(a, "from_unit"), arg_str(a, "to_unit")))
            .tags(&["utility"]),
    );
    registry.add(
        Tool::new("world_time", "Current time and date in another city, country, or IANA timezone.",
            schema(json!({"place": {"type": "string", "description": "City/country (Arabic or English)"}}), &["place"]),
            Risk::Read,
            |a| async move { world_time(&arg_str(&a, "place")) })
            .with_summary(|a| format!("معرفة الوقت في {}", arg_str(a, "place")))
            .tags(&["utility"]),
    );
}

/// A number given as a number or as text, Arabic digits too.
fn number_arg(value: &Value) -> Option<f64> {
    value.as_f64().or_else(|| {
        let text: String = value.as_str()?.chars().map(|c| match c {
            '٠'..='٩' => char::from(b'0' + (c as u32 - '٠' as u32) as u8),
            '٫' => '.',
            _ => c,
        }).collect();
        text.trim().parse().ok()
    })
}

fn world_time(place: &str) -> Result<String, String> {
    let zone = timezones::resolve(place)?;
    let there = Utc::now().with_timezone(&zone);
    let offset_there = there.offset().fix().local_minus_utc();
    let offset_here = Local::now().offset().local_minus_utc();
    let difference = f64::from(offset_there - offset_here) / 3600.0;
    let sign = if difference >= 0.0 { "+" } else { "-" };
    Ok(format!(
        "{place} ({}): {} (UTC{}, {sign}{}h from local)",
        zone.name(),
        there.format("%A %Y-%m-%d %H:%M"),
        there.format("%z"),
        format_number(difference.abs()),
    ))
}

mod units {
    //! Factors to each category's base unit; temperatures go through Celsius.

    const CATEGORIES: &[(&str, &[(&str, f64)])] = &[
        ("length", &[("mm", 0.001), ("cm", 0.01), ("m", 1.0), ("km", 1000.0), ("in", 0.0254), ("ft", 0.3048),
                     ("yd", 0.9144), ("mi", 1609.344), ("nmi", 1852.0)]),
        ("mass", &[("mg", 1e-6), ("g", 0.001), ("kg", 1.0), ("t", 1000.0), ("oz", 0.028349523125), ("lb", 0.45359237)]),
        ("volume", &[("ml", 0.001), ("l", 1.0), ("m3", 1000.0), ("tsp", 0.00492892), ("tbsp", 0.0147868),
                     ("cup", 0.24), ("floz", 0.0295735), ("gal", 3.785411784)]),
        ("area", &[("m2", 1.0), ("km2", 1e6), ("cm2", 1e-4), ("ha", 1e4), ("acre", 4046.8564224),
                   ("ft2", 0.09290304), ("dunam", 1000.0)]),
        ("speed", &[("m/s", 1.0), ("km/h", 1.0 / 3.6), ("mph", 0.44704), ("knot", 0.514444)]),
        ("time", &[("s", 1.0), ("min", 60.0), ("h", 3600.0), ("day", 86400.0), ("week", 604800.0), ("year", 31_557_600.0)]),
        ("data", &[("b", 1.0), ("kb", 1e3), ("mb", 1e6), ("gb", 1e9), ("tb", 1e12), ("kib", 1024.0),
                   ("mib", 1048576.0), ("gib", 1073741824.0), ("tib", 1099511627776.0)]),
    ];
    const TEMPERATURES: &[&str] = &["c", "f", "k"];

    const ALIASES: &[(&str, &str)] = &[
        // length
        ("millimeter", "mm"), ("ملم", "mm"), ("مليمتر", "mm"), ("ملليمتر", "mm"), ("centimeter", "cm"), ("سم", "cm"),
        ("سنتيمتر", "cm"), ("سنتي", "cm"), ("meter", "m"), ("metre", "m"), ("متر", "m"), ("أمتار", "m"), ("امتار", "m"),
        ("kilometer", "km"), ("kilometre", "km"), ("كم", "km"), ("كيلومتر", "km"), ("كيلو متر", "km"), ("inch", "in"),
        ("inches", "in"), ("إنش", "in"), ("انش", "in"), ("بوصة", "in"), ("foot", "ft"), ("feet", "ft"), ("قدم", "ft"),
        ("أقدام", "ft"), ("yard", "yd"), ("ياردة", "yd"), ("mile", "mi"), ("miles", "mi"), ("ميل", "mi"), ("أميال", "mi"),
        ("اميال", "mi"), ("nautical mile", "nmi"), ("ميل بحري", "nmi"),
        // mass
        ("milligram", "mg"), ("ملغ", "mg"), ("مليغرام", "mg"), ("gram", "g"), ("غ", "g"), ("غرام", "g"), ("جرام", "g"),
        ("kilogram", "kg"), ("kilo", "kg"), ("كغ", "kg"), ("كيلوغرام", "kg"), ("كيلوجرام", "kg"), ("كيلو", "kg"),
        ("ton", "t"), ("tonne", "t"), ("طن", "t"), ("ounce", "oz"), ("أونصة", "oz"), ("اونصة", "oz"), ("pound", "lb"),
        ("lbs", "lb"), ("رطل", "lb"), ("باوند", "lb"),
        // volume
        ("milliliter", "ml"), ("مل", "ml"), ("مليلتر", "ml"), ("liter", "l"), ("litre", "l"), ("لتر", "l"),
        ("cubic meter", "m3"), ("متر مكعب", "m3"), ("teaspoon", "tsp"), ("ملعقة صغيرة", "tsp"), ("tablespoon", "tbsp"),
        ("ملعقة كبيرة", "tbsp"), ("cups", "cup"), ("كوب", "cup"), ("fl oz", "floz"), ("gallon", "gal"), ("جالون", "gal"),
        ("غالون", "gal"),
        // area
        ("sqm", "m2"), ("متر مربع", "m2"), ("square meter", "m2"), ("square kilometer", "km2"), ("كيلومتر مربع", "km2"),
        ("كم2", "km2"), ("square centimeter", "cm2"), ("hectare", "ha"), ("هكتار", "ha"), ("فدان", "acre"),
        ("square foot", "ft2"), ("sqft", "ft2"), ("قدم مربع", "ft2"), ("دونم", "dunam"),
        // speed
        ("kph", "km/h"), ("kmh", "km/h"), ("كم/س", "km/h"), ("كيلومتر في الساعة", "km/h"), ("ميل في الساعة", "mph"),
        ("knots", "knot"), ("عقدة", "knot"), ("mps", "m/s"),
        // time
        ("sec", "s"), ("second", "s"), ("seconds", "s"), ("ثانية", "s"), ("ثواني", "s"), ("minute", "min"),
        ("minutes", "min"), ("دقيقة", "min"), ("دقائق", "min"), ("hour", "h"), ("hours", "h"), ("hr", "h"), ("ساعة", "h"),
        ("ساعات", "h"), ("days", "day"), ("d", "day"), ("يوم", "day"), ("أيام", "day"), ("ايام", "day"), ("weeks", "week"),
        ("أسبوع", "week"), ("اسبوع", "week"), ("years", "year"), ("سنة", "year"), ("سنوات", "year"), ("عام", "year"),
        // data
        ("byte", "b"), ("bytes", "b"), ("بايت", "b"), ("kilobyte", "kb"), ("كيلوبايت", "kb"), ("megabyte", "mb"),
        ("ميجابايت", "mb"), ("ميغابايت", "mb"), ("gigabyte", "gb"), ("جيجابايت", "gb"), ("غيغابايت", "gb"), ("جيجا", "gb"),
        ("terabyte", "tb"), ("تيرابايت", "tb"),
        // temperature
        ("celsius", "c"), ("°c", "c"), ("مئوية", "c"), ("سيلسيوس", "c"), ("درجة مئوية", "c"), ("fahrenheit", "f"),
        ("°f", "f"), ("فهرنهايت", "f"), ("kelvin", "k"), ("كلفن", "k"),
    ];

    fn alias(unit: &str) -> Option<&'static str> {
        ALIASES.iter().find(|(name, _)| *name == unit).map(|(_, canonical)| *canonical)
    }

    /// The unit's short name: "Kilometers" → "km".
    fn canonical(raw: &str) -> String {
        let unit = raw.trim().to_lowercase();
        if let Some(found) = alias(&unit) {
            return found.into();
        }
        unit.strip_suffix('s').and_then(alias).map_or(unit, str::to_string)
    }

    fn category(unit: &str) -> Option<&'static str> {
        if TEMPERATURES.contains(&unit) {
            return Some("temperature");
        }
        CATEGORIES.iter().find(|(_, table)| table.iter().any(|(u, _)| *u == unit)).map(|(name, _)| *name)
    }

    fn factor(unit: &str) -> f64 {
        CATEGORIES.iter().flat_map(|(_, table)| table.iter()).find(|(u, _)| *u == unit).map_or(1.0, |(_, f)| *f)
    }

    fn to_celsius(value: f64, unit: &str) -> f64 {
        match unit {
            "f" => (value - 32.0) * 5.0 / 9.0,
            "k" => value - 273.15,
            _ => value,
        }
    }

    fn from_celsius(value: f64, unit: &str) -> f64 {
        match unit {
            "f" => value * 9.0 / 5.0 + 32.0,
            "k" => value + 273.15,
            _ => value,
        }
    }

    pub fn convert(value: f64, from: &str, to: &str) -> Result<f64, String> {
        let (source, target) = (canonical(from), canonical(to));
        let source_kind = category(&source).ok_or(format!("unknown unit {from:?}"))?;
        let target_kind = category(&target).ok_or(format!("unknown unit {to:?}"))?;
        if source_kind != target_kind {
            return Err(format!("cannot convert {source_kind} to {target_kind}"));
        }
        if source_kind == "temperature" {
            return Ok(from_celsius(to_celsius(value, &source), &target));
        }
        Ok(value * factor(&source) / factor(&target))
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn conversions() {
            assert!((convert(10.0, "km", "mi").unwrap() - 6.2137).abs() < 1e-3);
            assert_eq!(convert(100.0, "c", "f").unwrap(), 212.0);
            assert_eq!(convert(1.0, "كيلو", "غرام").unwrap(), 1000.0);
            assert_eq!(convert(2.0, "Hours", "minutes").unwrap(), 120.0);
            assert_eq!(convert(1.0, "GiB", "MiB").unwrap(), 1024.0);
            assert!(convert(1.0, "kg", "km").unwrap_err().contains("mass to length"));
            assert!(convert(1.0, "parsec", "km").is_err());
        }
    }
}

mod timezones {
    use chrono_tz::{Tz, TZ_VARIANTS};

    const CITIES: &[(&str, &str)] = &[
        // Arab world
        ("مكة", "Asia/Riyadh"), ("المدينة", "Asia/Riyadh"), ("الرياض", "Asia/Riyadh"), ("جدة", "Asia/Riyadh"),
        ("السعودية", "Asia/Riyadh"), ("riyadh", "Asia/Riyadh"), ("mecca", "Asia/Riyadh"), ("makkah", "Asia/Riyadh"),
        ("jeddah", "Asia/Riyadh"), ("دبي", "Asia/Dubai"), ("أبوظبي", "Asia/Dubai"), ("ابوظبي", "Asia/Dubai"),
        ("الإمارات", "Asia/Dubai"), ("الامارات", "Asia/Dubai"), ("dubai", "Asia/Dubai"), ("abu dhabi", "Asia/Dubai"),
        ("القاهرة", "Africa/Cairo"), ("مصر", "Africa/Cairo"), ("الإسكندرية", "Africa/Cairo"), ("الاسكندرية", "Africa/Cairo"),
        ("cairo", "Africa/Cairo"), ("عمان", "Asia/Amman"), ("عمّان", "Asia/Amman"), ("الأردن", "Asia/Amman"),
        ("الاردن", "Asia/Amman"), ("amman", "Asia/Amman"), ("مسقط", "Asia/Muscat"), ("سلطنة عمان", "Asia/Muscat"),
        ("muscat", "Asia/Muscat"), ("بغداد", "Asia/Baghdad"), ("العراق", "Asia/Baghdad"), ("baghdad", "Asia/Baghdad"),
        ("دمشق", "Asia/Damascus"), ("سوريا", "Asia/Damascus"), ("damascus", "Asia/Damascus"), ("بيروت", "Asia/Beirut"),
        ("لبنان", "Asia/Beirut"), ("beirut", "Asia/Beirut"), ("القدس", "Asia/Jerusalem"), ("فلسطين", "Asia/Hebron"),
        ("غزة", "Asia/Gaza"), ("الخليل", "Asia/Hebron"), ("رام الله", "Asia/Hebron"), ("gaza", "Asia/Gaza"),
        ("الدوحة", "Asia/Qatar"), ("قطر", "Asia/Qatar"), ("doha", "Asia/Qatar"), ("الكويت", "Asia/Kuwait"),
        ("kuwait", "Asia/Kuwait"), ("المنامة", "Asia/Bahrain"), ("البحرين", "Asia/Bahrain"), ("manama", "Asia/Bahrain"),
        ("صنعاء", "Asia/Aden"), ("عدن", "Asia/Aden"), ("اليمن", "Asia/Aden"), ("sanaa", "Asia/Aden"),
        ("الخرطوم", "Africa/Khartoum"), ("السودان", "Africa/Khartoum"), ("khartoum", "Africa/Khartoum"),
        ("طرابلس", "Africa/Tripoli"), ("ليبيا", "Africa/Tripoli"), ("tripoli", "Africa/Tripoli"), ("تونس", "Africa/Tunis"),
        ("tunis", "Africa/Tunis"), ("الجزائر", "Africa/Algiers"), ("algiers", "Africa/Algiers"),
        ("الرباط", "Africa/Casablanca"), ("الدار البيضاء", "Africa/Casablanca"), ("المغرب", "Africa/Casablanca"),
        ("rabat", "Africa/Casablanca"), ("casablanca", "Africa/Casablanca"), ("نواكشوط", "Africa/Nouakchott"),
        ("موريتانيا", "Africa/Nouakchott"),
        // World
        ("لندن", "Europe/London"), ("london", "Europe/London"), ("uk", "Europe/London"), ("باريس", "Europe/Paris"),
        ("paris", "Europe/Paris"), ("برلين", "Europe/Berlin"), ("berlin", "Europe/Berlin"), ("ألمانيا", "Europe/Berlin"),
        ("مدريد", "Europe/Madrid"), ("madrid", "Europe/Madrid"), ("روما", "Europe/Rome"), ("rome", "Europe/Rome"),
        ("إسطنبول", "Europe/Istanbul"), ("اسطنبول", "Europe/Istanbul"), ("تركيا", "Europe/Istanbul"),
        ("istanbul", "Europe/Istanbul"), ("أنقرة", "Europe/Istanbul"), ("موسكو", "Europe/Moscow"), ("moscow", "Europe/Moscow"),
        ("نيويورك", "America/New_York"), ("new york", "America/New_York"), ("nyc", "America/New_York"),
        ("واشنطن", "America/New_York"), ("washington", "America/New_York"), ("شيكاغو", "America/Chicago"),
        ("chicago", "America/Chicago"), ("لوس أنجلوس", "America/Los_Angeles"), ("لوس انجلوس", "America/Los_Angeles"),
        ("los angeles", "America/Los_Angeles"), ("san francisco", "America/Los_Angeles"), ("تورنتو", "America/Toronto"),
        ("toronto", "America/Toronto"), ("طوكيو", "Asia/Tokyo"), ("tokyo", "Asia/Tokyo"), ("اليابان", "Asia/Tokyo"),
        ("بكين", "Asia/Shanghai"), ("الصين", "Asia/Shanghai"), ("beijing", "Asia/Shanghai"), ("شنغهاي", "Asia/Shanghai"),
        ("سيول", "Asia/Seoul"), ("seoul", "Asia/Seoul"), ("دلهي", "Asia/Kolkata"), ("الهند", "Asia/Kolkata"),
        ("delhi", "Asia/Kolkata"), ("mumbai", "Asia/Kolkata"), ("كراتشي", "Asia/Karachi"), ("باكستان", "Asia/Karachi"),
        ("karachi", "Asia/Karachi"), ("طهران", "Asia/Tehran"), ("إيران", "Asia/Tehran"), ("tehran", "Asia/Tehran"),
        ("جاكرتا", "Asia/Jakarta"), ("jakarta", "Asia/Jakarta"), ("كوالالمبور", "Asia/Kuala_Lumpur"),
        ("ماليزيا", "Asia/Kuala_Lumpur"), ("سنغافورة", "Asia/Singapore"), ("singapore", "Asia/Singapore"),
        ("سيدني", "Australia/Sydney"), ("sydney", "Australia/Sydney"), ("utc", "UTC"), ("gmt", "UTC"), ("غرينتش", "UTC"),
    ];

    /// A city or country (Arabic or English), an IANA name, or a zone's last part ("Oslo").
    pub fn resolve(place: &str) -> Result<Tz, String> {
        let key = place.trim().to_lowercase();
        if key.is_empty() {
            return Err("place is required".into());
        }
        let bare = key.strip_prefix("ال").unwrap_or(&key);
        let known = CITIES.iter().find(|(city, _)| *city == key || *city == bare);
        if let Some(zone) = known.and_then(|(_, zone)| zone.parse().ok()) {
            return Ok(zone);
        }
        if let Ok(zone) = place.trim().parse() {
            return Ok(zone);
        }
        let wanted = key.replace(' ', "_");
        TZ_VARIANTS
            .iter()
            .find(|zone| zone.name().rsplit('/').next().is_some_and(|last| last.to_lowercase() == wanted))
            .copied()
            .ok_or(format!("unknown city or timezone {place:?}; try an IANA name like Europe/Oslo"))
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn places() {
            assert_eq!(resolve("عمّان").unwrap().name(), "Asia/Amman");
            assert_eq!(resolve("القاهرة").unwrap().name(), "Africa/Cairo");
            assert_eq!(resolve("Tokyo").unwrap().name(), "Asia/Tokyo");
            assert_eq!(resolve("Europe/Oslo").unwrap().name(), "Europe/Oslo");
            assert_eq!(resolve("oslo").unwrap().name(), "Europe/Oslo");
            assert!(resolve("Atlantis").is_err());
        }
    }
}
