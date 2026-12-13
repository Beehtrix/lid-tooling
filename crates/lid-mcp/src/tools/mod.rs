pub mod check;
pub mod discover;
pub mod find_refs;
pub mod fix;
pub mod get_segment;
pub mod impact;
pub mod init;
pub mod list_decisions;
pub mod list_segments;
pub mod list_specs;
pub mod next_id;
pub mod read_file;
pub mod search;
pub mod stamp;
pub mod status;
pub mod write_segment;
pub mod write_spec;

/// A check's explanation as Markdown for the `lid://checks/<id>` resource: the
/// same summary and details `lidc explain <id>` prints.
#[must_use]
pub fn explain_text(id: lid_core::CheckId) -> String {
    let e = id.explain();
    format!(
        "# `{}`\n\n**Severity:** {}\n\n{}\n\n{}\n",
        id.as_str(),
        e.severity,
        e.summary,
        e.details
    )
}
