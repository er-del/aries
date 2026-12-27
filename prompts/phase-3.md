# Phase 3: providers

Read `PROGRESS.md`, `PLAN.md`, and these parts of `ARIES_PROMPT.md`: "Rules", "Agent loop", "Providers".

1. Check each provider's current official docs before writing its settings.
2. Put model IDs, limits and image support in a config file.
3. Stream replies and run each command as soon as its line is complete.
4. Store keys in Windows Credential Manager, entered through an Aries command with hidden input.
5. Add rate limit backoff, opt-in failover and the first-screenshot disclosure.

**Done when:** tests against a local mock server cover streaming, partial lines, bad output, rate limits and failover; a local model never fails over to a hosted one without consent; and one real request succeeds for each provider I have added a key for. List the providers you could not test.
