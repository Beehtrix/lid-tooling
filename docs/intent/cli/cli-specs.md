---
prefix: CLI
---

# cli specs

**LLD**: docs/intent/cli/cli-design.md

- [x] **CLI-001**: The lidc check command shall exit 0 when there are no findings, 1 on a finding at or above --fail-on, and 2 on an unknown check ID.
- [x] **CLI-002**: The lidc --json check output shall give every located finding its path and line.
- [x] **CLI-010**: While --json is given, the system shall report errors as JSON.
- [x] **CLI-011**: While --json is given, the lidc init command shall report what it created as JSON.
- [x] **CLI-012**: The system shall offer a specs query command, filtered by prefix and status, that reports each spec's file and line.
- [x] **CLI-013**: The lidc next-id command shall print the ID that lid_add_spec would assign next in a segment, without changing any file.
- [x] **CLI-014**: The lidc refs command shall report every citation of the given spec IDs with its file, line and kind.
- [x] **CLI-015**: The lidc explain command shall print, for a check ID, what the check guards, its severity and how to fix its findings.
- [x] **CLI-016**: The lidc impact command shall map each given file to the spec IDs it cites or defines, their segments, and the segments that depend on them.
- [x] **CLI-017**: When lidc init has scaffolded a project, lidc check --fail-on warning on it shall exit 0.
- [x] **CLI-018**: If lidc init is given a segment ID or spec prefix that could not load, then it shall exit 2 and write nothing.
- [x] **CLI-019**: When lidc check is given a baseline file, it shall report and gate on only the findings the baseline does not record, matching a recorded finding even after it moves to another line.
- [x] **CLI-020**: The lidc fix command shall list the spec-marker changes that resolve current spec-status-counts and coverage findings.
- [x] **CLI-021**: If lidc fix is not given --apply, then it shall leave every file unchanged.
- [x] **CLI-022**: When lidc check is given --base with a git revision, it shall also report a lost-links warning for each spec that was implemented and cited by tests or code at that revision and now is uncited and either open, deferred or deleted, without changing the repository.
- [x] **CLI-023**: If lidc check is given --base with a revision that does not name a commit, then it shall exit 2 with an error naming the revision.
- [x] **CLI-024**: When lidc check is given --results with a JUnit XML path or glob, it shall also report the proven-coverage findings for the test cases those files record.
- [x] **CLI-025**: If a --results pattern matches no file, or names a file that is not JUnit XML, then lidc check shall exit 2 with an error naming it.
- [x] **CLI-026**: When lidc stamp is run, it shall stamp the given spec IDs, or without IDs every implemented spec a test cites, with the --verdict text or ok, and print each stamped spec, or with --json the stamps file path and the stamped IDs, hashes and verdicts.
- [x] **CLI-027**: If lidc stamp is given an ID that is not defined or not implemented, then it shall exit 2 without changing any file.
- [x] **CLI-028**: Where index.yaml sets settings.results, when lidc check is run with neither --results nor --no-results, and with no --only that leaves out proven-coverage, it shall add the proven-coverage findings for the JUnit files the patterns match from the project root, and exit 2 when a pattern matches no file.
- [x] **CLI-029**: Where index.yaml sets settings.base, when lidc check is run with neither --base nor --no-base, and with no --only that leaves out lost-links, it shall add the lost-links findings against that revision, and exit 2 when it names no commit.
- [x] **CLI-030**: When lidc check is given --results or --base, it shall use them instead of settings.results or settings.base.
- [x] **CLI-031**: If lidc fix --apply cannot write a fix, then it shall exit 2 with an error naming that fix and every fix written before it.
- [x] **CLI-032**: When lidc init keeps an existing AGENTS.md, it shall say whether the file already has the LID block (a `## LID` or `## Linked-Intent Development` heading) or the block was not added.
