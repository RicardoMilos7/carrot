# Branching setup wizard

Run from the repository root:

```sh
carrot run --offline packages/radish/examples/branching_wizard.ct
```

Choose **Team workspace** for a three-step flow or **Personal workspace** to
skip straight to review. Try submitting an empty team name: **Validate name**
starts a pending check and **Complete validation** finishes the mock check.
An empty name leaves you on the same step and restores focus to the name field.
With a valid name, review opens and focuses **Finish setup**. Use **Back** from
review to edit the retained draft, or **Start over** to clear it and restore
focus to the first choice.

The example uses a manual completion button so you can inspect the pending
state. Real asynchronous validators should associate a request token with the
pending step and discard responses after **Back** or **Start over**. The progress
label names the active step, and validation status appears beside the field.
Automated focus checks do not replace testing with a platform screen reader.
