//! Looks at the tables of a database nobody wrote a recipe for, and proposes one.

use harbor_core::connect::{Engine, Found, FoundColumn, Select, propose};
use harbor_core::zone::Zone;

use super::{Failure, Reader, Result, Take};

/// Enough rows to tell what a column holds.
const ROWS: usize = 200;
const MOST_TABLES: usize = 500;

#[derive(Default)]
struct Rows(Vec<Vec<String>>);

impl Take for Rows {
    fn headings(&mut self, _names: &[String]) -> Result<()> {
        Ok(())
    }
    fn row(&mut self, cells: &[Option<&str>]) -> Result<()> {
        self.0.push(cells.iter().map(|c| c.unwrap_or_default().trim().to_string()).collect());
        Ok(())
    }
}

impl Reader {
    /// A first recipe, for a person to read and correct. None when no table looks like members or memberships.
    pub async fn look(&mut self, source: &str, engine: Engine, zone: Zone) -> Result<Option<String>> {
        let mut listed = Rows::default();
        self.source.begin().await?;
        self.source.columns(&mut listed).await?;
        self.source.end().await?;
        let mut found: Vec<Found> = Vec::new();
        for row in listed.0 {
            let [schema, table, name, kind] = <[String; 4]>::try_from(row).map_err(|_| Failure::Broke { at: "The list of tables".into() })?;
            let column = FoundColumn { name, kind };
            let full = found.len() == MOST_TABLES;
            match found.last_mut() {
                Some(last) if last.schema == schema && last.table == table => last.columns.push(column),
                _ if full => break,
                _ => found.push(Found { schema, table, columns: vec![column], rows: Vec::new() }),
            }
        }
        for f in &mut found {
            let columns: Vec<&str> = f.columns.iter().map(|c| c.name.as_str()).collect();
            // A name with a quotation mark in it cannot be asked for, and a table nobody opened is not needed.
            let Ok(select) = Select::columns(engine, &f.schema, &f.table, &columns, Some(ROWS)) else { continue };
            let mut rows = Rows::default();
            // Each on its own, because one refused table would end what the others are read in.
            self.source.begin().await?;
            let read = self.source.read(&f.table, &select, &mut rows).await;
            match read {
                Ok(()) => f.rows = rows.0,
                Err(Failure::NoRight { .. } | Failure::Said { .. }) => {}
                Err(e) => return Err(e),
            }
            self.source.end().await?;
        }
        found.retain(|f| !f.rows.is_empty());
        Ok(propose(source, engine, zone, &found))
    }
}
