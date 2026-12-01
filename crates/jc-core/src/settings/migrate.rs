//! Forward migration of a settings file's table to [`SETTINGS_SCHEMA`], before it is decoded.
//!
//! A file is only ever migrated forward. A file newer than this build is refused and left as it
//! is, so an older build never rewrites what a newer one wrote.

use toml::{Table, Value};

use super::InvalidSettings;
use super::schema::SETTINGS_SCHEMA;

/// One forward step: rewrites a table written at schema `from` into the shape of `from + 1`.
/// It returns a short reason when the table can't be migrated.
pub(super) type Step = fn(&mut Table) -> Result<(), &'static str>;

/// The forward steps, by the schema each one starts from. A schema change that only adds fields
/// with defaults needs no step: the version number alone moves forward.
const STEPS: &[(u32, Step)] = &[];

/// Migrates `table` to [`SETTINGS_SCHEMA`] in place, and returns the schema the file was
/// written at.
pub(super) fn migrate(table: &mut Table) -> Result<u32, InvalidSettings> {
    let found = read_schema(table)?;
    migrate_with(table, found, SETTINGS_SCHEMA, STEPS)?;
    Ok(found)
}

/// Reads the table's `schema` number.
fn read_schema(table: &Table) -> Result<u32, InvalidSettings> {
    match table.get("schema") {
        None => Err(InvalidSettings::MissingSchema),
        Some(Value::Integer(n)) => match u32::try_from(*n) {
            Ok(n) if n >= 1 => Ok(n),
            _ => Err(InvalidSettings::BadSchema),
        },
        Some(_) => Err(InvalidSettings::BadSchema),
    }
}

/// Runs every step from `found` up to `current`, setting the table's `schema` as it goes.
fn migrate_with(
    table: &mut Table,
    found: u32,
    current: u32,
    steps: &[(u32, Step)],
) -> Result<(), InvalidSettings> {
    if found > current {
        return Err(InvalidSettings::NewerSchema {
            found,
            supported: current,
        });
    }
    for from in found..current {
        if let Some((_, step)) = steps.iter().find(|(start, _)| *start == from) {
            step(table).map_err(|reason| InvalidSettings::Migration { from, reason })?;
        }
        table.insert("schema".to_owned(), Value::Integer(i64::from(from + 1)));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(text: &str) -> Table {
        text.parse().expect("test table parses")
    }

    fn rename_host_to_name(table: &mut Table) -> Result<(), &'static str> {
        let host = table.remove("host").ok_or("no `host` field")?;
        table.insert("name".to_owned(), host);
        Ok(())
    }

    fn add_flag(table: &mut Table) -> Result<(), &'static str> {
        table.insert("flag".to_owned(), Value::Boolean(true));
        Ok(())
    }

    #[test]
    fn current_schema_is_left_alone() {
        let mut t = table("schema = 3\nname = \"a\"\n");
        let before = t.clone();
        migrate_with(&mut t, 3, 3, &[(1, rename_host_to_name)]).expect("migrates");
        assert_eq!(t, before);
    }

    #[test]
    fn steps_run_in_order_and_gaps_only_bump_the_number() {
        let mut t = table("schema = 1\nhost = \"a\"\n");
        let steps: &[(u32, Step)] = &[(3, add_flag), (1, rename_host_to_name)];
        migrate_with(&mut t, 1, 4, steps).expect("migrates");
        assert_eq!(t, table("schema = 4\nname = \"a\"\nflag = true\n"));
    }

    #[test]
    fn a_failing_step_names_its_schema() {
        let mut t = table("schema = 1\n");
        let err = migrate_with(&mut t, 1, 2, &[(1, rename_host_to_name)]).expect_err("fails");
        assert!(matches!(err, InvalidSettings::Migration { from: 1, .. }));
    }

    #[test]
    fn a_newer_schema_is_refused_untouched() {
        let mut t = table("schema = 9\nname = \"a\"\n");
        let before = t.clone();
        let err = migrate_with(&mut t, 9, 2, &[]).expect_err("refused");
        assert!(matches!(
            err,
            InvalidSettings::NewerSchema {
                found: 9,
                supported: 2
            }
        ));
        assert_eq!(t, before);
    }

    #[test]
    fn schema_must_be_a_positive_integer() {
        assert!(matches!(
            read_schema(&table("name = \"a\"\n")),
            Err(InvalidSettings::MissingSchema)
        ));
        for bad in [
            "schema = 0",
            "schema = -1",
            "schema = \"1\"",
            "schema = 1.5",
            "schema = 4294967296",
        ] {
            assert!(
                matches!(read_schema(&table(bad)), Err(InvalidSettings::BadSchema)),
                "{bad}"
            );
        }
        assert_eq!(read_schema(&table("schema = 2")).expect("reads"), 2);
    }

    #[test]
    fn the_real_table_reaches_the_current_schema() {
        let mut t = table("schema = 1\nname = \"a\"\n");
        assert_eq!(migrate(&mut t).expect("migrates"), 1);
        assert_eq!(
            t.get("schema"),
            Some(&Value::Integer(i64::from(SETTINGS_SCHEMA)))
        );
    }
}
