---
prefix: MCP
---

# mcp specs

**LLD**: docs/intent/mcp/mcp-design.md

## Protocol and errors

- [x] **MCP-001**: The server shall list every tool with an object input schema.
- [x] **MCP-010**: When a tool call fails, the server shall set isError to true.
- [x] **MCP-011**: When a write tool fails, the server shall leave every file unchanged.
- [x] **MCP-012**: When project_root is not in a LID project, the server shall fail the call.

## lid_check

- [x] **MCP-020**: When lid_check is given an unknown check ID, the server shall fail the call.
- [x] **MCP-021**: The lid_check tool shall give every located finding its path and line.
- [x] **MCP-022**: The lid_check tool shall count every finding, info included, in its total.
- [x] **MCP-023**: The lid_check tool shall report the discovered project root.

## File tools stay inside the project

- [x] **MCP-030**: If a file tool is given an absolute path, then the server shall refuse it.
- [x] **MCP-031**: If a file tool's path resolves through a symlink to a location outside the project, then the server shall refuse it.
- [x] **MCP-032**: The file tools shall resolve paths against the discovered project root.
- [x] **MCP-033**: If a file tool's project_root is not in a LID project, then the server shall refuse the call.
- [x] **MCP-034**: If a file tool's path names a hidden file or directory, then the server shall refuse it.
- [x] **MCP-035**: If a write would land outside the project through a symlink, then the server shall refuse it and write nothing.

## Lookups

- [x] **MCP-040**: When lid_list_specs is filtered by segment, the server shall return exactly the specs that segment owns.
- [x] **MCP-041**: The lid_get_segment tool shall return exactly the segment's own specs.
- [x] **MCP-042**: Where a segment's specs file declares a prefix, lid_get_segment shall return the specs with that prefix.
- [x] **MCP-043**: The lid_list_specs tool shall give each spec its line.

## Writes

- [x] **MCP-050**: If lid_add_spec names a segment that is not in index.yaml, then the server shall refuse it and create nothing.
- [x] **MCP-051**: If lid_add_spec is given an ID outside the segment's effective prefix, then the server shall refuse it.
- [x] **MCP-052**: Where lid_add_spec is given a section, the server shall place the spec under that section.
- [x] **MCP-053**: When lid_append_to_design_doc creates a design doc, the server shall scaffold it so that lld-decisions does not warn.
- [x] **MCP-055**: If lid_add_spec is given an ID that a longer prefix of another segment owns, then the server shall refuse it.
- [x] **MCP-054**: When files change outside the server, the next call shall see the change.
- [x] **MCP-060**: The server shall offer the next free spec ID for a segment.
- [x] **MCP-061**: The server instructions shall describe the stateless project_root contract.
- [x] **MCP-062**: The lid_impact tool shall return the same impact as lidc --json impact for the same files.
- [x] **MCP-063**: The server shall serve each check's explanation as the resource lid://checks/<id>.
- [x] **MCP-064**: When lid_check is given a baseline file inside the project, it shall leave out of its findings and counts the findings the baseline records, and report how many.
- [x] **MCP-065**: The lid_fix tool shall list the spec-marker changes that resolve current findings.
- [x] **MCP-066**: If lid_fix is not given apply true, then it shall leave every file unchanged.
- [x] **MCP-067**: When lid_check is given a base git revision, it shall add a lost-links warning for each spec that was implemented and cited at that revision and has since lost its marker or been deleted along with its last citation, and shall return an error result for a revision that does not name a commit.
- [x] **MCP-068**: When lid_check is given results, paths or globs of JUnit XML files inside the project, it shall add the proven-coverage findings for the test cases they record, and shall return an error result for a pattern that matches no file or leads outside the project.
- [x] **MCP-069**: The lid_stamp tool shall stamp the given spec IDs, or every implemented spec a test cites, with the given verdict or ok, and return the stamps file path and the stamped IDs, hashes and verdicts, or an error result for an ID that is not defined or not implemented.
- [x] **MCP-070**: If a write tool would scaffold the docs/intent/ tree in a schema_version 1 project, then it shall fail and leave the project unchanged.
- [x] **MCP-071**: When lid_check is called without results or base, it shall use the project's settings.results and settings.base, unless checks leaves out proven-coverage or lost-links; results [] or base "" shall use none.
- [x] **MCP-072**: If the docs/arrows/index.yaml a tool finds does not load, then the server shall return an error result that says the index is invalid and gives the load error, not that the directory is not a LID project.
- [x] **MCP-073**: The lid_find_spec_references tool shall say whether a spec file defines the spec ID, so an undefined ID is told apart from a defined one nothing cites.
- [x] **MCP-074**: If lid_list_specs is filtered by a registered segment that has no specs file, then the server shall return an error result saying so, not an empty list.
- [x] **MCP-075**: If lid_fix with apply true cannot write a fix, then the server shall return an error result naming that fix and every fix written before it, and saying when the project no longer loads after them.
- [x] **MCP-076**: The lid_append_to_design_doc tool shall append its content at the end of the design doc, so content that does not start with its own ## heading belongs to the doc's last section.
