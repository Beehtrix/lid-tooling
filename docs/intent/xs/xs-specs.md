---
prefix: XS
---

# xs specs

**LLD**: docs/intent/xs/xs-design.md

- [x] **XS-001**: The lidc --json check output shall carry the same findings as lid-core.
- [x] **XS-002**: The lid_check tool shall carry the same findings as lid-core, by check, severity and path.
- [x] **XS-003**: The lid_check tool shall carry the same findings as lid-core, line numbers included.
- [x] **XS-004**: The lid-lsp server shall publish every located lid-core finding as a diagnostic on its file.
- [x] **XS-005**: The lidc --json specs output shall equal lid_list_specs for the same segment, status and prefix filters.
- [x] **XS-006**: The lidc --json next-id output shall equal lid_next_spec_id for every segment.
- [x] **XS-007**: The lidc --json refs output shall give, for every spec ID, the same answer as lid_find_spec_references: whether the ID is defined, and its citations.
- [x] **XS-008**: When a spec ID is defined twice, lidc --json check, lid_check and lid-lsp shall each give the duplicate finding the first definition as a related location.
- [x] **XS-009**: Where index.yaml sets settings.checks or settings.baseline, lidc check, lid_check and lid-lsp shall report the same findings: those of the listed checks that the baseline does not record.
- [x] **XS-010**: The lidc --json check and lid_check outputs shall give every finding path relative to the project root, `/`-separated.
- [x] **XS-011**: The lidc --json check and lid_check outputs shall give every finding the same id, one that stays the same when the finding moves to another line and differs for a finding about another spec.
- [x] **XS-012**: Where index.yaml sets settings.results, lidc check, lid_check and lid-lsp shall report the same proven-coverage findings.
- [x] **XS-013**: While a stamped spec's text or a test block citing it is edited in an open, unsaved buffer, lid-lsp shall publish its staleness warning, and shall clear it when the edit is undone or the buffer is closed with the files on disk unchanged.
- [x] **XS-014**: The lid-mcp tool results and the lidc --json query outputs shall give every `file` and `path` relative to the project root, `/`-separated.
