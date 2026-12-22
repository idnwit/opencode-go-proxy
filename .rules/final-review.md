# Final review

The last design and architecture guardrail before merge.
It runs beside browser e2e. Browser e2e proves behavior; this gate proves structure. Neither replaces the other.

Sources: the `onion` preset (`brickie preset onion`) and [software design philosophy](https://gist.github.com/giangndm/60ab56204ad2c64c149f6bb297f75862).
`O1..O9` below are the preset's `P1..P9`, renamed because `P1..P4` are this repo's principles in [decisions.md](decisions.md).

## Roles

| Role | Who | Does | Never does |
|---|---|---|---|
| Scout | One Haiku-class subagent per card and unit | Scores one card, reports every suspicion | Edits, decides, reads outside its inputs |
| Judge | Main agent | Runs machine gates, builds inputs, verifies every report, decides | Forwards a scout finding without opening the cited line |

Scouts over-report on purpose. A false alarm costs the judge one lookup; a missed defect costs a redesign.

## Order

Go top-down. Fix a `Blocker` at one step before starting the next, because lower layers depend on it.

| Step | Card | Unit (one scout each) | Inputs, and nothing else |
|---|---|---|---|
| 0 | Machine gates | Whole workspace | Judge runs the four commands in `AGENTS.md` › Verification |
| 1 | A — Intent | One change | Changed-file list, PR description or commit message, spec diff, diff of each other file with at most 60 changed lines, every deleted line of the change, `decisions.md` › Core principles |
| 2 | B — Level | One changed `brickie.toml` | That file, and its diff |
| 3 | C — Brick | One changed crate | `Cargo.toml`, crate root, `README.md`, the brick's entry and links, output of `brickie interface <parent>/<brick>` |
| 4 | D — File | One changed production `.rs` file, at most 500 lines | That file or line range, its brick's tag, its production line count |
| 5 | E — Coverage | One changed spec | Spec diff, every `TBD:` line of that spec, changed-file list, full diff of changed tests |
| 6 | Judge | All reports | Cited lines, then the owning rule |

- Skip a card only when its unit did not change. Record `<card>: N/A — <reason>`.
- Split a file over 500 lines into ranges on item boundaries. Each range gets its own scout.
- Scouts never re-check what step 0 proves: cycles, undeclared edges, complexity limits, formatting, lints.

## Scoring

Every question is phrased so that **yes means a defect**.

| Score | Meaning | Required evidence |
|---|---|---|
| `2` | No. The scout looked and found no defect | What was inspected |
| `1` | Suspect, or the inputs cannot answer | The doubt, or the missing input |
| `0` | Yes. Defect found | `file:line` and the line quoted verbatim |
| `N/A` | The question's subject does not exist in this unit | What is absent |

- Torn between `2` and `1`, give `1`. Torn between `1` and `0`, give `0`.
- Report every occurrence, one row each. Do not stop at the first.
- Never average scores. The lowest score decides the card.

## Card A — Intent

| ID | Question | Severity | Rule |
|---|---|---|---|
| A1 | Does behavior change without a change to an owning spec? | Blocker | `spec-first.md` |
| A2 | Does any changed file serve no stated purpose, spec, or roadmap ID? | Major | `decisions.md` traceability |
| A3 | Does the change alter a principle, `brickie.toml` rule or limit, dependency, or existing test assertion without saying so? | Blocker | `decisions.md` autonomy |
| A4 | Does the change contradict `P1..P4`, or pick a lower one over a higher one? | Blocker | `decisions.md` principles |
| A5 | Does the change edit a brick tagged `kit` or `contract` to add one feature? Shared code inside a feature does not count. | Major | gist §2, horizontal growth |
| A6 | Does the change mix unrelated purposes, such as a feature and a refactor? | Major | `engineering.md` General |

## Card B — Level

Dependencies point inward: `bin → app → {feature, adapter} → kit or contract`. Features and adapters are peers.

| ID | Question | Severity | Rule |
|---|---|---|---|
| B1 | Does a kit or contract have a rule or link to a feature, adapter, app, or bin? | Blocker | O1 |
| B2 | Does a feature have a non-test rule or link to a concrete adapter instead of its `contract`? | Blocker | O7, O8 |
| B3 | Does a feature link to another feature, or an adapter link to a feature or another adapter? Ignore test-scoped links. | Major | O1, O4 |
| B4 | Does anything other than an app select a concrete adapter outside tests? | Blocker | O8 |
| B5 | Does a bin link to anything except an app? | Blocker | O8 |
| B6 | Count every `[[brick]]` in the file, whatever its tag, then subtract those tagged `bin`. Is the result over 9? State the count. | Major | O3 |
| B7 | Does a `desc` join unrelated jobs, or name a mechanism in a kit or contract? | Major | O2, O9 |
| B8 | Does any `rule` target a whole composite when its links use only some children, or have no link at all? | Major | O7 |
| B9 | Does the diff loosen a rule, limit, or `exports` list? | Blocker | `decisions.md` autonomy |

## Card C — Brick

C1 applies to `kit` and `contract`. C2 also applies to `feature` and `service`. For any other tag, answer `N/A`.

| ID | Question | Severity | Rule |
|---|---|---|---|
| C1 | Does a kit or contract depend on an HTTP, database, provider, or async-runtime crate outside `dev-dependencies`? | Blocker | O2 |
| C2 | Does a public signature or error expose a type from such a crate? | Blocker | O2 |
| C3 | Does the crate root hold logic beyond modules, re-exports, and small glue? | Major | `BRICKIE.md` 19 |
| C4 | Is a module `pub` where a private module plus re-export would do? | Major | O6, `BRICKIE.md` 20 |
| C5 | Does the `brickie interface` output show an export used only by tests, or by nothing? | Major | O4, O6 |
| C6 | Does the crate need "and" between unrelated jobs to describe it? | Major | O9 |
| C7 | Does the README name an item that the crate root or interface output does not have, or contradict them? | Major | `BRICKIE.md` 18, 22 |

## Card D — File

The three downstream protocol families (Anthropic Messages, Chat Completions, Responses) are not provider-specific. A provider name, model prefix, price, or provider-only field is.

| ID | Question | Severity | Rule |
|---|---|---|---|
| D1 | Does one function both perform I/O and compute a domain rule inline? Calling a kit or port for the rule is not a defect. | Major | O5 |
| D2 | Does a kit or contract read the clock, environment, randomness, network, or disk? | Blocker | O2, O5 |
| D3 | Does provider-specific behavior appear outside `crates/upstream/<provider>`? | Blocker | `AGENTS.md` Hard rules |
| D4 | Can a secret, auth header, cookie, or prompt reach a log, error, or `Debug` output? | Blocker | `engineering.md` Security |
| D5 | Is a lock guard returned, stored, or held across `.await` or I/O? Is a non-`parking_lot` lock used? | Blocker | `architecture.md` Ownership |
| D6 | Is a channel, buffer, or collection fed by requests unbounded? | Blocker | `P1`, `P4` |
| D7 | Is an error swallowed, defaulted, or turned into success without a reason comment? | Major | `P1`, `engineering.md` Errors |
| D8 | Does the file hold two or more unrelated responsibilities? | Major | `BRICKIE.md` 21 |
| D9 | Is a limit, timeout, or retry count an unnamed literal? | Major | `engineering.md` Async and I/O |
| D10 | Do the same 5 or more lines of logic appear twice in this input? | Major | O4 |
| D11 | Is there `unwrap()`, or `expect` without a proof message, outside tests? | Major | `engineering.md` Errors |
| D12 | Is a function over 60 lines, or the whole file over 500 production lines? Score a file of 301 to 500 lines `1`. | Major | `architecture.md` Budgets |

## Card E — Coverage

| ID | Question | Severity | Rule |
|---|---|---|---|
| E1 | Does a changed spec rule have no implementing file in the list? | Blocker | `decisions.md` traceability |
| E2 | Does a changed testable spec rule have no test name or assertion that proves it? Check each claim in the rule. | Major | `engineering.md` Testing |
| E3 | Does the code implement an open `TBD:`? | Blocker | `spec-first.md` |

## Scout prompt

Paste one card, not this file. Fill the brackets.

```text
You are a read-only design scout. Use only the file-reading tool. Do not edit files or run builds.
Unit: [path or range]   Brick tag: [kit|contract|feature|service|transport|adapter|app|bin]
Read only these inputs: [absolute paths, line ranges, or pasted text]
Do not open any other file. If an answer needs one, score 1 and name it.
Every question is phrased so that YES means a defect.
Scores: 2 = looked, no defect. 1 = suspect or cannot tell. 0 = defect. N/A = subject absent.
Torn between two scores? Give the lower. Report every occurrence. Over-report; a judge filters.
[paste the card table]
Reply only with this table, at least one row for every ID in order:
ID | score | file:line | exact quoted line | why, in one sentence
For 0 the quoted line is mandatory and must be copied character for character.
```

## Judging

1. Reject a report with a missing ID, and rerun that scout once.
2. Open every cited line for scores `0` and `1`, and answer the question again yourself.
3. Give each report exactly one ruling from the table.
4. Spot-check one `2` per card on a `Blocker` question. If it is wrong, redo that card yourself.
5. Merge reports with one root cause, and name the layer where the defect began.

| Ruling | When | Effect |
|---|---|---|
| Confirmed | The cited line shows the defect, and this change introduced or worsened it | Counts at its severity |
| Pre-existing | The defect is real, but was there before this change | Report to the user; does not block |
| Accepted | An upper-layer document explicitly allows it | Cite that document |
| False alarm | The quote is absent, or the line does not show the defect | State the reason in one line |

A suspicion the judge cannot settle is Confirmed until the owner decides.

| Verdict | Condition |
|---|---|
| `BLOCKED` | At least one Confirmed `Blocker` |
| `FIX OR ACCEPT` | No Confirmed `Blocker`, at least one Confirmed `Major`; the owner chooses |
| `PASS` | Nothing Confirmed, step 0 is green, and browser e2e passes or is `N/A` |

Never relax a rule, limit, or test to change a verdict. Escalation follows [review.md](review.md).
