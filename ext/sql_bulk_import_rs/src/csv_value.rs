use std::error::Error;

use tiberius::{ColumnData, numeric::Numeric, time::time::Date};

// Julian day numbers of the epochs SQL Server counts days from
const JULIAN_DAY_0001_01_01: i64 = 1_721_426;
const JULIAN_DAY_1900_01_01: i64 = 2_415_021;

const MINUTES_PER_DAY: i64 = 24 * 60;

/// Formats a database value as CSV text, following how SQL Server itself displays the type.
/// Nulls become empty fields.
///
/// The match is deliberately exhaustive so an unhandled type is a compile error, not lost data.
pub fn to_csv_value(value: ColumnData<'_>) -> Result<String, Box<dyn Error>> {
    let text = match value {
        ColumnData::U8(v) => v.map(|v| v.to_string()),
        ColumnData::I16(v) => v.map(|v| v.to_string()),
        ColumnData::I32(v) => v.map(|v| v.to_string()),
        ColumnData::I64(v) => v.map(|v| v.to_string()),
        ColumnData::F32(v) => v.map(|v| v.to_string()),
        ColumnData::F64(v) => v.map(|v| v.to_string()),
        ColumnData::Bit(v) => v.map(|v| if v { "1" } else { "0" }.to_string()),
        ColumnData::String(v) => v.map(|v| v.into_owned()),
        ColumnData::Guid(v) => v.map(|v| v.to_string().to_uppercase()),
        ColumnData::Binary(v) => v.map(|v| format_binary(&v)),
        ColumnData::Numeric(v) => v.map(format_numeric),
        ColumnData::Xml(v) => v.map(|v| v.to_string()),
        ColumnData::DateTime(v) => v
            .map(|v| {
                // Counted in 1/300ths of a second, displayed rounded to the millisecond
                let milliseconds = (v.seconds_fragments() as u64 * 10 + 1) / 3;
                format_datetime(JULIAN_DAY_1900_01_01 + v.days() as i64, milliseconds, 3)
            })
            .transpose()?,
        ColumnData::SmallDateTime(v) => v
            .map(|v| {
                // Despite the name, smalldatetime "fragments" are minutes
                let seconds = v.seconds_fragments() as u64 * 60;
                format_datetime(JULIAN_DAY_1900_01_01 + v.days() as i64, seconds, 0)
            })
            .transpose()?,
        ColumnData::Date(v) => v
            .map(|v| format_date(JULIAN_DAY_0001_01_01 + v.days() as i64))
            .transpose()?,
        ColumnData::Time(v) => v.map(|v| format_time(v.increments(), v.scale())),
        ColumnData::DateTime2(v) => v
            .map(|v| {
                let day = JULIAN_DAY_0001_01_01 + v.date().days() as i64;
                format_datetime(day, v.time().increments(), v.time().scale())
            })
            .transpose()?,
        ColumnData::DateTimeOffset(v) => v
            .map(|v| {
                let utc = v.datetime2();
                format_datetime_offset(
                    JULIAN_DAY_0001_01_01 + utc.date().days() as i64,
                    utc.time().increments(),
                    utc.time().scale(),
                    v.offset() as i64,
                )
            })
            .transpose()?,
    };

    Ok(text.unwrap_or_default())
}

fn format_binary(bytes: &[u8]) -> String {
    let hex: String = bytes.iter().map(|byte| format!("{byte:02X}")).collect();
    format!("0x{hex}")
}

// tiberius' own Display puts the sign in the wrong place for negative values
fn format_numeric(value: Numeric) -> String {
    let scale = value.scale() as usize;
    let sign = if value.value() < 0 { "-" } else { "" };
    let digits = format!("{:0>width$}", value.value().unsigned_abs(), width = scale + 1);
    let (integer, fraction) = digits.split_at(digits.len() - scale);

    if fraction.is_empty() {
        format!("{sign}{integer}")
    } else {
        format!("{sign}{integer}.{fraction}")
    }
}

fn format_date(julian_day: i64) -> Result<String, Box<dyn Error>> {
    Ok(Date::from_julian_day(i32::try_from(julian_day)?)?.to_string())
}

/// `increments` is the time since midnight in units of 10^-scale seconds
fn format_time(increments: u64, scale: u8) -> String {
    let per_second = 10u64.pow(scale as u32);
    let seconds = increments / per_second;
    let time = format!("{:02}:{:02}:{:02}", seconds / 3600, seconds / 60 % 60, seconds % 60);

    if scale == 0 {
        time
    } else {
        format!("{time}.{:0width$}", increments % per_second, width = scale as usize)
    }
}

fn format_datetime(julian_day: i64, increments: u64, scale: u8) -> Result<String, Box<dyn Error>> {
    Ok(format!("{} {}", format_date(julian_day)?, format_time(increments, scale)))
}

/// The date and time are sent as UTC, but displayed in the value's own offset
fn format_datetime_offset(
    utc_julian_day: i64,
    utc_increments: u64,
    scale: u8,
    offset_minutes: i64,
) -> Result<String, Box<dyn Error>> {
    let per_minute = 60 * 10i64.pow(scale as u32);
    let per_day = MINUTES_PER_DAY * per_minute;
    let local = utc_increments as i64 + offset_minutes * per_minute;
    let datetime = format_datetime(
        utc_julian_day + local.div_euclid(per_day),
        local.rem_euclid(per_day) as u64,
        scale,
    )?;

    let sign = if offset_minutes < 0 { '-' } else { '+' };
    let offset = offset_minutes.abs();
    Ok(format!("{datetime} {sign}{:02}:{:02}", offset / 60, offset % 60))
}
