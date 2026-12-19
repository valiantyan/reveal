pub mod index;
pub mod query;
pub mod scoped;

pub use index::{GlobalIndex, IndexStatus, SearchResultSet};
pub use query::SearchQuery;
pub use scoped::search_folder;
