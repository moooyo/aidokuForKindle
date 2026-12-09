//! Persistent categories for library grouping.

use anyhow::Result;
use rusqlite::Connection;

use super::Store;

const BUILTIN_IDS: [&str; 3] = ["reading", "planned", "completed"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Category {
    pub id: String,
    pub name: String,
    pub builtin: bool,
    pub book_count: u64,
}

pub(super) fn ensure_categories_in_tx(connection: &Connection) -> Result<()> {
    connection.execute_batch(
        "CREATE TABLE IF NOT EXISTS categories (
             id TEXT PRIMARY KEY,
             name TEXT NOT NULL,
             builtin INTEGER NOT NULL DEFAULT 0 CHECK(builtin IN (0,1))
         );
         INSERT OR IGNORE INTO categories(id,name,builtin) VALUES
             ('reading','reading',1),('planned','planned',1),('completed','completed',1);
         INSERT OR IGNORE INTO categories(id,name,builtin)
             SELECT DISTINCT category,category,0 FROM books
             WHERE category<>'' AND category NOT IN ('reading','planned','completed');",
    )?;
    Ok(())
}

impl Store {
    /// Include legacy category references written after startup without changing
    /// the database from a read-only projection.
    pub fn categories(&self) -> Result<Vec<Category>> {
        read_categories(&self.connection)
    }
}

fn read_categories(connection: &Connection) -> Result<Vec<Category>> {
    let mut statement = connection.prepare(
        "WITH known(id,name,builtin) AS (
             SELECT id,name,builtin FROM categories
             UNION ALL
             SELECT DISTINCT b.category,b.category,0 FROM books AS b
             WHERE b.category<>'' AND NOT EXISTS(
                 SELECT 1 FROM categories AS c WHERE c.id=b.category)
         )
         SELECT k.id,k.name,k.builtin,
             (SELECT count(*) FROM books AS b WHERE b.in_library=1 AND b.category=k.id)
         FROM known AS k
         ORDER BY CASE k.id WHEN 'reading' THEN 0 WHEN 'planned' THEN 1
             WHEN 'completed' THEN 2 ELSE 3 END,k.name COLLATE NOCASE,k.id",
    )?;
    Ok(statement
        .query_map([], |row| {
            let id: String = row.get(0)?;
            Ok(Category {
                builtin: BUILTIN_IDS.contains(&id.as_str()),
                id,
                name: row.get(1)?,
                book_count: row.get(3)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::Book;

    fn book(id: &str, category: &str, in_library: bool) -> Book {
        Book {
            id: id.into(),
            source_id: "source".into(),
            remote_id: id.into(),
            title: format!("Book {id}"),
            category: category.into(),
            in_library,
            unread: 3,
            ..Book::default()
        }
    }

    #[test]
    fn categories_include_builtins_and_custom_book_categories_with_library_counts() {
        let store = Store::open(":memory:").unwrap();
        for value in [
            book("one", "reading", true),
            book("two", "reading", false),
            book("legacy", "Imported category", true),
        ] {
            store.upsert_book(&value).unwrap();
        }
        let categories = store.categories().unwrap();
        assert_eq!(categories.len(), 4);
        assert_eq!(categories[0].id, "reading");
        assert!(categories[0].builtin);
        assert_eq!(categories[0].book_count, 1);
        assert_eq!(categories[1].id, "planned");
        assert_eq!(categories[2].id, "completed");
        assert_eq!(categories[3].id, "Imported category");
        assert!(!categories[3].builtin);
        assert_eq!(categories[3].book_count, 1);
    }
}
