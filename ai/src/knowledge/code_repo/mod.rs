//! 代码知识库引擎（Git 裸仓缓存 + 纯 Rust 双引擎静态索引 + 渐进式 AI 引导 + 实时查询）。

pub mod git;
pub mod guide;
pub mod index_schema;
pub mod indexer;
pub mod parsers;
pub mod query;
pub mod service;
pub mod tantivy_code;

pub use git::{GitDiffResult, GitFileChange};
pub use query::{
    CodeCallerHit, CodeEntryHit, CodeFileSummary, CodeGrepMatch, CodeSourceReadResult,
    CodeSymbolHit, CodeTranslationHit, CodeTreeEntry, CodeWidgetHit,
};
pub use service::{
    CodeDiffRequest, CodeGuideGenerateInput, CodeGuideUpsertInput, CodeOverviewResponse,
    CodeSearchRequest,
};
