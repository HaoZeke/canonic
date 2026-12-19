//! Tantivy-backed full-text index for search and near-duplicate detection.

use crate::corpus::{walk_responses, CannedResponse};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use tantivy::collector::TopDocs;
use tantivy::query::QueryParser;
use tantivy::schema::{
    Field, IndexRecordOption, Schema, TextFieldIndexing, TextOptions, Value, STORED, STRING,
};
use tantivy::{doc, Index, IndexWriter, ReloadPolicy, TantivyDocument};

/// One document stored in the search index.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct IndexDoc {
    pub id: String,
    pub title: String,
    pub content: String,
    pub path: String,
    pub tags: Vec<String>,
    pub sop: Option<String>,
}

/// A ranked hit from Tantivy BM25 search.
#[derive(Debug, Clone, PartialEq)]
pub struct SearchHit {
    pub id: String,
    pub score: f64,
    pub title: String,
    pub snippet: String,
    pub path: PathBuf,
}

/// A pair of near-duplicate responses for curation.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct DedupePair {
    pub left_id: String,
    pub right_id: String,
    pub score: f64,
    pub left_path: String,
    pub right_path: String,
    pub reason: String,
}

/// Default index directory (gitignored) under the working tree.
pub fn default_index_dir() -> PathBuf {
    PathBuf::from(".canonic-index")
}

struct Fields {
    id: Field,
    title: Field,
    body: Field,
    path: Field,
    tags: Field,
    sop: Field,
}

fn build_schema() -> (Schema, Fields) {
    let mut builder = Schema::builder();
    let id = builder.add_text_field("id", STRING | STORED);
    let text_indexing = TextFieldIndexing::default()
        .set_tokenizer("default")
        .set_index_option(IndexRecordOption::WithFreqsAndPositions);
    let text_opts = TextOptions::default()
        .set_indexing_options(text_indexing)
        .set_stored();
    let title = builder.add_text_field("title", text_opts.clone());
    let body = builder.add_text_field("body", text_opts.clone());
    let path = builder.add_text_field("path", STRING | STORED);
    let tags = builder.add_text_field("tags", text_opts);
    let sop = builder.add_text_field("sop", STRING | STORED);
    let schema = builder.build();
    (
        schema,
        Fields {
            id,
            title,
            body,
            path,
            tags,
            sop,
        },
    )
}

impl From<&CannedResponse> for IndexDoc {
    fn from(r: &CannedResponse) -> Self {
        IndexDoc {
            id: r.id.clone(),
            title: r.title.clone(),
            content: r.content.clone(),
            path: r.path.display().to_string(),
            tags: r.tags.clone(),
            sop: r.sop.clone(),
        }
    }
}

/// Tokenize for pure lexical helpers (tests / jaccard).
pub fn tokenize(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(|s| s.to_string())
        .collect()
}

fn jaccard_sets(ta: &HashSet<String>, tb: &HashSet<String>) -> f64 {
    if ta.is_empty() && tb.is_empty() {
        return 1.0;
    }
    if ta.is_empty() || tb.is_empty() {
        return 0.0;
    }
    let inter = ta.intersection(tb).count() as f64;
    let union = (ta.len() + tb.len()) as f64 - inter;
    inter / union
}

/// Jaccard similarity over token sets (pure; used as a second signal for dedupe tests).
pub fn jaccard_similarity(a: &str, b: &str) -> f64 {
    let ta: HashSet<String> = tokenize(a).into_iter().collect();
    let tb: HashSet<String> = tokenize(b).into_iter().collect();
    jaccard_sets(&ta, &tb)
}

fn ensure_safe_index_dir(path: &Path) -> Result<()> {
    if path.as_os_str().is_empty()
        || path == Path::new("/")
        || path == Path::new(".")
        || path == Path::new("..")
    {
        bail!("refusing to replace unsafe index path {}", path.display());
    }
    if let Ok(canon) = path.canonicalize() {
        if canon == Path::new("/") {
            bail!("refusing to replace index that resolves to /");
        }
    }
    Ok(())
}

fn staging_path(index_dir: &Path) -> PathBuf {
    let parent = index_dir
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let base = index_dir
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("index");
    parent.join(format!(".{base}.{}.{nanos}.staging", std::process::id()))
}

/// Build the new index beside `dest`, then rename it into place.
///
/// The previous directory is moved aside first. A symlink at `dest` is renamed
/// as a directory entry, so the link target is not deleted or written through.
fn replace_dir(staging: &Path, dest: &Path) -> Result<()> {
    let backup = staging.with_file_name(format!(
        ".{}.bak",
        dest.file_name().and_then(|s| s.to_str()).unwrap_or("index")
    ));
    if fs::symlink_metadata(&backup).is_ok() {
        remove_path(&backup).with_context(|| format!("clear {}", backup.display()))?;
    }
    if fs::symlink_metadata(dest).is_ok() {
        fs::rename(dest, &backup).with_context(|| format!("move aside {}", dest.display()))?;
    }
    if let Err(e) = fs::rename(staging, dest) {
        if fs::symlink_metadata(&backup).is_ok() && fs::symlink_metadata(dest).is_err() {
            let _ = fs::rename(&backup, dest);
        }
        return Err(e).with_context(|| format!("activate index {}", dest.display()));
    }
    if fs::symlink_metadata(&backup).is_ok() {
        let _ = remove_path(&backup);
    }
    Ok(())
}

fn remove_path(path: &Path) -> std::io::Result<()> {
    let meta = fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() || meta.is_file() {
        fs::remove_file(path)
    } else {
        fs::remove_dir_all(path)
    }
}

fn populate_index(index_dir: &Path, responses: &[CannedResponse]) -> Result<usize> {
    let (schema, fields) = build_schema();
    let index = Index::create_in_dir(index_dir, schema)?;
    let mut writer: IndexWriter = index.writer(50_000_000)?;
    let mut n = 0usize;
    for r in responses {
        let tags = r.tags.join(" ");
        let sop = r.sop.clone().unwrap_or_default();
        writer.add_document(doc!(
            fields.id => r.id.as_str(),
            fields.title => r.title.as_str(),
            fields.body => r.content.as_str(),
            fields.path => r.path.display().to_string(),
            fields.tags => tags.as_str(),
            fields.sop => sop.as_str(),
        ))?;
        n += 1;
    }
    writer.commit()?;
    Ok(n)
}

/// Reindex all markdown responses under `corpus_dir` into Tantivy at `index_dir`.
/// Returns number of documents written.
pub fn reindex(corpus_dir: &Path, index_dir: &Path) -> Result<usize> {
    ensure_safe_index_dir(index_dir)?;
    let responses = walk_responses(corpus_dir)?;
    let parent = index_dir
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
    let staging = staging_path(index_dir);
    let built = (|| {
        fs::create_dir_all(&staging).with_context(|| format!("create {}", staging.display()))?;
        let n = populate_index(&staging, &responses)?;
        replace_dir(&staging, index_dir)?;
        Ok(n)
    })();
    if built.is_err() && fs::symlink_metadata(&staging).is_ok() {
        let _ = fs::remove_dir_all(&staging);
    }
    built
}

fn open_index(index_dir: &Path) -> Result<(Index, Fields)> {
    if !index_dir.exists() {
        bail!("index not found at {}", index_dir.display());
    }
    let index = Index::open_in_dir(index_dir)
        .with_context(|| format!("open tantivy index {}", index_dir.display()))?;
    let schema = index.schema();
    let fields = Fields {
        id: schema.get_field("id")?,
        title: schema.get_field("title")?,
        body: schema.get_field("body")?,
        path: schema.get_field("path")?,
        tags: schema.get_field("tags")?,
        sop: schema.get_field("sop")?,
    };
    Ok((index, fields))
}

fn field_text(doc: &TantivyDocument, field: Field) -> String {
    doc.get_first(field)
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string()
}

/// Strip characters that break Tantivy's query parser; keep alphanumeric terms.
pub fn sanitize_query(query: &str) -> String {
    tokenize(query).join(" ")
}

fn collect_hits(
    searcher: &tantivy::Searcher,
    parser: &QueryParser,
    fields: &Fields,
    query: &str,
    limit: usize,
) -> Result<Vec<SearchHit>> {
    let query = sanitize_query(query);
    if query.is_empty() || limit == 0 {
        return Ok(vec![]);
    }
    let q = parser
        .parse_query(&query)
        .with_context(|| format!("parse query {query:?}"))?;
    let top = searcher.search(&q, &TopDocs::with_limit(limit))?;
    let mut hits = Vec::new();
    for (score, addr) in top {
        let retrieved: TantivyDocument = searcher.doc(addr)?;
        let id = field_text(&retrieved, fields.id);
        let title = field_text(&retrieved, fields.title);
        let body = field_text(&retrieved, fields.body);
        let path = field_text(&retrieved, fields.path);
        hits.push(SearchHit {
            id,
            score: score as f64,
            title,
            snippet: snippet_for(&body, &query),
            path: PathBuf::from(path),
        });
    }
    Ok(hits)
}

/// Search the Tantivy index with BM25. Returns hits sorted by score desc.
pub fn search(index_dir: &Path, query: &str, limit: usize) -> Result<Vec<SearchHit>> {
    let (index, fields) = open_index(index_dir)?;
    let reader = index
        .reader_builder()
        .reload_policy(ReloadPolicy::Manual)
        .try_into()?;
    let searcher = reader.searcher();
    let parser = QueryParser::for_index(&index, vec![fields.title, fields.body, fields.tags]);
    collect_hits(&searcher, &parser, &fields, query, limit)
}

/// Map a byte offset in `flat.to_lowercase()` back to a char index in `flat`.
///
/// Some scalars expand when lowercased (`İ` becomes `i` plus a combining dot),
/// so a char count of the lowercase prefix is not an index into `flat`.
fn flat_char_index_for_lower_byte(flat: &str, lower_byte: usize) -> usize {
    let mut consumed = 0usize;
    for (idx, ch) in flat.chars().enumerate() {
        let mut add = 0usize;
        for low in ch.to_lowercase() {
            add += low.len_utf8();
        }
        if lower_byte < consumed + add {
            return idx;
        }
        consumed += add;
        if consumed == lower_byte {
            return idx + 1;
        }
    }
    flat.chars().count()
}

fn snippet_for(text: &str, query: &str) -> String {
    let flat = text.replace('\n', " ");
    if flat.is_empty() {
        return String::new();
    }
    let lower = flat.to_lowercase();
    let mut pos = None;
    for qt in tokenize(query) {
        if let Some(i) = lower.find(qt.as_str()) {
            pos = Some(i);
            break;
        }
    }
    let match_char = pos
        .map(|i| flat_char_index_for_lower_byte(&flat, i))
        .unwrap_or(0);
    let start_char = match_char.saturating_sub(40);
    let total_chars = flat.chars().count();
    let end_char = (start_char + 120).min(total_chars);
    let mut s: String = flat
        .chars()
        .skip(start_char)
        .take(end_char - start_char)
        .collect();
    if start_char > 0 {
        s = format!("...{s}");
    }
    if end_char < total_chars {
        s.push_str("...");
    }
    s
}

fn more_than_three_chars(word: &str) -> bool {
    word.chars().nth(3).is_some()
}

/// Build a short self-query for near-duplicate search from a response.
pub fn self_query_for(doc: &CannedResponse) -> String {
    let mut parts = vec![doc.title.clone()];
    let words: Vec<_> = doc
        .content
        .split_whitespace()
        .filter(|w| more_than_three_chars(w))
        .take(40)
        .map(|s| s.trim_matches(|c: char| !c.is_alphanumeric() && c != '-'))
        .filter(|s| !s.is_empty())
        .collect();
    parts.push(words.join(" "));
    parts.join(" ")
}

/// Find near-duplicate pairs using Tantivy self-queries plus optional Jaccard floor.
///
/// For each document, query the index with a content-derived query and flag other
/// documents that rank above `score_threshold` (excluding self). Pairs are unique
/// and ordered by score desc.
fn align_pair(
    id_a: &str,
    path_a: &str,
    id_b: &str,
    path_b: &str,
) -> (String, String, String, String) {
    if id_a <= id_b {
        (
            id_a.to_string(),
            path_a.to_string(),
            id_b.to_string(),
            path_b.to_string(),
        )
    } else {
        (
            id_b.to_string(),
            path_b.to_string(),
            id_a.to_string(),
            path_a.to_string(),
        )
    }
}

pub fn find_duplicates(
    index_dir: &Path,
    corpus_dir: &Path,
    score_threshold: f64,
    per_doc_limit: usize,
) -> Result<Vec<DedupePair>> {
    let docs = walk_responses(corpus_dir)?;
    let token_sets: Vec<HashSet<String>> = docs
        .iter()
        .map(|d| tokenize(&d.content).into_iter().collect())
        .collect();
    let mut id_at: HashMap<&str, usize> = HashMap::with_capacity(docs.len());
    for (i, doc) in docs.iter().enumerate() {
        id_at.entry(doc.id.as_str()).or_insert(i);
    }
    let (index, fields) = open_index(index_dir)?;
    let reader = index
        .reader_builder()
        .reload_policy(ReloadPolicy::Manual)
        .try_into()?;
    let searcher = reader.searcher();
    let parser = QueryParser::for_index(&index, vec![fields.title, fields.body, fields.tags]);
    let mut pairs: Vec<DedupePair> = Vec::new();
    let mut seen_keys: HashSet<(String, String)> = HashSet::new();
    let limit = per_doc_limit.max(2);

    for (doc_i, doc) in docs.iter().enumerate() {
        let q = self_query_for(doc);
        if q.trim().is_empty() {
            continue;
        }
        let hits = collect_hits(&searcher, &parser, &fields, &q, limit)?;
        for hit in hits {
            if hit.id == doc.id {
                continue;
            }
            if hit.score < score_threshold {
                continue;
            }
            let doc_path = doc.path.display().to_string();
            let (left_id, left_path, right_id, right_path) =
                align_pair(&doc.id, &doc_path, &hit.id, &hit.path.display().to_string());
            if !seen_keys.insert((left_id.clone(), right_id.clone())) {
                continue;
            }
            let jacc = id_at
                .get(hit.id.as_str())
                .map(|i| jaccard_sets(&token_sets[doc_i], &token_sets[*i]))
                .unwrap_or(0.0);
            pairs.push(DedupePair {
                left_id,
                right_id,
                score: hit.score,
                left_path,
                right_path,
                reason: format!(
                    "tantivy self-query hit score={:.3}; content jaccard={jacc:.3}",
                    hit.score
                ),
            });
        }
    }
    pairs.sort_by(|x, y| {
        y.score
            .partial_cmp(&x.score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    Ok(pairs)
}

/// Pure near-dup detection on an in-memory list via Jaccard (no Tantivy I/O).
pub fn find_duplicates_jaccard(docs: &[CannedResponse], threshold: f64) -> Vec<DedupePair> {
    let sets: Vec<HashSet<String>> = docs
        .iter()
        .map(|d| tokenize(&d.content).into_iter().collect())
        .collect();
    let mut pairs = Vec::new();
    for i in 0..docs.len() {
        for j in (i + 1)..docs.len() {
            let score = jaccard_sets(&sets[i], &sets[j]);
            if score >= threshold {
                let (left_id, left_path, right_id, right_path) = align_pair(
                    &docs[i].id,
                    &docs[i].path.display().to_string(),
                    &docs[j].id,
                    &docs[j].path.display().to_string(),
                );
                pairs.push(DedupePair {
                    left_id,
                    right_id,
                    score,
                    left_path,
                    right_path,
                    reason: format!("content jaccard={score:.3}"),
                });
            }
        }
    }
    pairs.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    pairs
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn tokenize_splits_and_lowercases() {
        assert_eq!(
            tokenize("Hello, Project-Space!"),
            vec!["hello", "project", "space"]
        );
    }

    #[test]
    fn jaccard_high_for_near_duplicates() {
        let a = "project space is not a backup or archive on the cluster";
        let b = "project space is not a backup archive for cluster users";
        let c = "small compute request needs an sbu calculation for gpu nodes";
        assert!(jaccard_similarity(a, b) > jaccard_similarity(a, c));
        assert!(jaccard_similarity(a, b) > 0.3);
    }

    #[test]
    fn reindex_and_search_ranks_project_space_query() {
        let dir = tempfile::tempdir().unwrap();
        let corpus = dir.path().join("responses");
        fs::create_dir_all(&corpus).unwrap();
        fs::write(
            corpus.join("resp-project-space-not-backup.md"),
            "---\nid: resp-project-space-not-backup\ntitle: Project space is not a backup\nprefix: resp\nsop: none\n---\n\nProject space is not a backup or archive. Use tape for long-term retention.\n",
        )
        .unwrap();
        fs::write(
            corpus.join("resp-small-compute-sbu-calculation.md"),
            "---\nid: resp-small-compute-sbu-calculation\ntitle: SBU calculation\nprefix: resp\nsop: none\n---\n\nSmall compute needs an SBU calculation for GPU and CPU hours.\n",
        )
        .unwrap();

        let idx = dir.path().join("index");
        let n = reindex(&corpus, &idx).unwrap();
        assert_eq!(n, 2);
        let n2 = reindex(&corpus, &idx).unwrap();
        assert_eq!(n2, 2);
        let hits = search(&idx, "project space backup archive tape", 5).unwrap();
        assert!(!hits.is_empty());
        assert_eq!(hits[0].id, "resp-project-space-not-backup");
        assert!(hits[0].score > 0.0);
    }

    #[test]
    fn find_duplicates_flags_near_copy() {
        let dir = tempfile::tempdir().unwrap();
        let corpus = dir.path().join("responses");
        fs::create_dir_all(&corpus).unwrap();
        let body = "Project space on the cluster is user-managed working storage and not a backup system for research data that must be archived offline.";
        fs::write(
            corpus.join("resp-a.md"),
            format!("---\nid: resp-a\ntitle: Project space note A\nprefix: resp\nsop: none\n---\n\n{body}\n"),
        )
        .unwrap();
        fs::write(
            corpus.join("resp-b.md"),
            format!("---\nid: resp-b\ntitle: Project space note B\nprefix: resp\nsop: none\n---\n\n{body} Please confirm your backup plan.\n"),
        )
        .unwrap();
        fs::write(
            corpus.join("resp-c.md"),
            "---\nid: resp-c\ntitle: Unrelated SBU math\nprefix: resp\nsop: none\n---\n\nGPU hours and thin node SBU rates for small compute grants.\n",
        )
        .unwrap();

        let idx = dir.path().join("index");
        reindex(&corpus, &idx).unwrap();
        // Low threshold so near-copies surface; unrelated should not pair with them at high score.
        let pairs = find_duplicates(&idx, &corpus, 0.1, 5).unwrap();
        assert!(
            pairs.iter().any(|p| {
                (p.left_id == "resp-a" && p.right_id == "resp-b")
                    || (p.left_id == "resp-b" && p.right_id == "resp-a")
            }),
            "expected a/b pair, got {pairs:?}"
        );
    }

    #[test]
    fn jaccard_dedupe_pure_path() {
        let docs = vec![
            CannedResponse {
                id: "resp-a".into(),
                title: "A".into(),
                prefix: Some("resp".into()),
                sop: Some("none".into()),
                body: String::new(),
                content: "alpha beta gamma delta shared tokens for test".into(),
                path: PathBuf::from("a.md"),
                tags: vec![],
            },
            CannedResponse {
                id: "resp-b".into(),
                title: "B".into(),
                prefix: Some("resp".into()),
                sop: Some("none".into()),
                body: String::new(),
                content: "alpha beta gamma delta shared tokens for test again".into(),
                path: PathBuf::from("b.md"),
                tags: vec![],
            },
            CannedResponse {
                id: "resp-c".into(),
                title: "C".into(),
                prefix: Some("resp".into()),
                sop: Some("none".into()),
                body: String::new(),
                content: "completely different vocabulary about licensing".into(),
                path: PathBuf::from("c.md"),
                tags: vec![],
            },
        ];
        let pairs = find_duplicates_jaccard(&docs, 0.5);
        assert_eq!(pairs.len(), 1);
        assert!(pairs[0].left_id == "resp-a" || pairs[0].right_id == "resp-a");
    }

    #[test]
    fn empty_query_returns_no_hits() {
        let dir = tempfile::tempdir().unwrap();
        let corpus = dir.path().join("responses");
        fs::create_dir_all(&corpus).unwrap();
        let mut f = fs::File::create(corpus.join("resp-x.md")).unwrap();
        writeln!(
            f,
            "---\nid: resp-x\ntitle: X\nprefix: resp\nsop: none\n---\n\nhello searchable\n"
        )
        .unwrap();
        let idx = dir.path().join("index");
        reindex(&corpus, &idx).unwrap();
        assert!(search(&idx, "   ", 5).unwrap().is_empty());
        assert!(search(&idx, "searchable", 0).unwrap().is_empty());
    }

    #[test]
    fn snippet_keeps_match_when_lowercase_expands() {
        let flat = "İmatchhere";
        let lower = flat.to_lowercase();
        assert_ne!(
            flat.chars().count(),
            lower.chars().count(),
            "expected expanding lowercase"
        );
        let snip = snippet_for(flat, "matchhere");
        assert!(snip.contains("matchhere"), "{snip}");
    }

    #[test]
    fn self_query_counts_unicode_scalars_not_bytes() {
        let doc = CannedResponse {
            id: "resp-u".into(),
            title: "T".into(),
            prefix: Some("resp".into()),
            sop: Some("none".into()),
            body: String::new(),
            content: "éé abcd".into(),
            path: PathBuf::from("resp-u.md"),
            tags: vec![],
        };
        let q = self_query_for(&doc);
        let terms: Vec<_> = q.split_whitespace().collect();
        assert!(terms.contains(&"abcd"), "{q}");
        assert!(!terms.iter().any(|w| w.contains('é')), "{q}");
    }

    #[test]
    fn jaccard_pairs_align_lower_id_with_its_path() {
        let mk = |id: &str, path: &str| CannedResponse {
            id: id.into(),
            title: "T".into(),
            prefix: Some("resp".into()),
            sop: Some("none".into()),
            body: String::new(),
            content: "alpha beta gamma delta shared tokens for test".into(),
            path: PathBuf::from(path),
            tags: vec![],
        };
        let docs = vec![mk("resp-b", "b.md"), mk("resp-a", "a.md")];
        let pairs = find_duplicates_jaccard(&docs, 0.9);
        assert_eq!(pairs.len(), 1);
        assert_eq!(pairs[0].left_id, "resp-a");
        assert_eq!(pairs[0].left_path, "a.md");
        assert_eq!(pairs[0].right_id, "resp-b");
        assert_eq!(pairs[0].right_path, "b.md");
    }

    #[test]
    fn reindex_refuses_filesystem_root() {
        let dir = tempfile::tempdir().unwrap();
        let corpus = dir.path().join("c");
        fs::create_dir_all(&corpus).unwrap();
        fs::write(corpus.join("a.md"), "# A\n").unwrap();
        let err = reindex(&corpus, Path::new("/")).unwrap_err();
        assert!(err.to_string().contains("refusing"), "{err}");
    }

    #[cfg(unix)]
    #[test]
    fn reindex_replaces_symlink_without_deleting_target() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let corpus = dir.path().join("responses");
        fs::create_dir_all(&corpus).unwrap();
        fs::write(corpus.join("resp-a.md"), "# A\n\nalpha beta\n").unwrap();
        let real = dir.path().join("real-index");
        fs::create_dir(&real).unwrap();
        fs::write(real.join("keep.txt"), "keep").unwrap();
        let link = dir.path().join("index");
        symlink(&real, &link).unwrap();
        reindex(&corpus, &link).unwrap();
        assert_eq!(fs::read_to_string(real.join("keep.txt")).unwrap(), "keep");
        let names: Vec<_> = fs::read_dir(&real)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names.len(), 1, "{names:?}");
        let meta = fs::symlink_metadata(&link).unwrap();
        assert!(meta.is_dir());
        assert!(!meta.file_type().is_symlink());
    }
}
