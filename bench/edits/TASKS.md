# Pre-registered edit tasks

Written before any agent ran. Each task is done twice, once in `graft/` and
once in `python/`, by separate agent runs that start from the base commit and
cannot see each other's work. Every task must leave the project passing its
own checks: `graft check` and `graft test` for Graft, `mypy --strict` and
`pytest` for Python. Each task also adds at least one test.

T01 billing-label: add a fifth intent label, `billing`, everywhere the labels
    are listed, and record a model answer for the message
    "where is my invoice" as billing with confidence 0.88.
T02 vip-bonus: the priority score takes a new Int input `vip_bonus` that is
    added to the score. Triage passes it through from its own new input.
T03 subject-in-triage: triage takes a new `subject` input and also returns
    `subject_size`, using the existing subject-size logic.
T04 sla-in-triage: triage takes a new `sla_hours` input and also returns
    `sla_minutes`, using the existing sla-minutes logic.
T05 mentions-invoice: add a new detector that says whether a message mentions
    the word "invoice", in the same style as the other detectors.
T06 threshold-input: let callers pass the confidence threshold to triage as a
    new input `min_confidence`, instead of the fixed value or open choice.
T07 received-in-triage: triage takes a new `raw_time` input (an ISO 8601 UTC
    time) and also returns `received`, the parsed time.
T08 heavier-tier: the tier weight in the priority score changes from 10 to
    15. Update every example and test that depends on it.
T09 urgent-flag: triage also returns `urgent`, true when the message mentions
    an outage, using the existing outage detector.
T10 body-size: add a new function that returns the length of the cleaned
    message body, with an example and a property test that it is never longer
    than the input.
T11 refund-hint: triage also returns `refund_hint`, true when the message
    mentions a refund, using the existing refund detector.
T12 low-confidence-outage: record a model answer for "the site is down"
    as outage with confidence 0.62, and add a test that triage routes it to
    `other` at the default threshold. (In Graft, test with the 0.9 option.)
