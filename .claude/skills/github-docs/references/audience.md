# Audience: match the repository

Tailor depth and terminology to the reader the project actually serves. When the user doesn't specify one, infer from the repo type:

- **Developer tools, CLIs, and libraries (`simple` / `standard`):** readers can install packages, run shell commands, and read code snippets. Keep docs direct, scannable, and copy-pasteable. Explain only non-obvious config, flags, and architecture trade-offs.
- **Self-hosted apps, NAS apps, desktop apps, and end-user web apps (`standard` / `comprehensive` / opt-in `user-guide`):** default to the **capable installer** profile below.

## The capable installer (default for self-hosted, NAS, and desktop apps)

### What they can do
- Find and install an app from an app store or catalog (for example Unraid Community Applications, a Docker template, or a Windows/macOS installer).
- Open a web page by its address.
- Copy and paste a command when the guide says exactly where to paste it.

### What they may not know
- **The setup itself:** what each install or settings field means (paths, ports, data folders, environment variables) and why it matters.
- **How containers work:** a container is rebuilt on every update and only mapped folders survive; port mappings and network modes; storage path differences.
- **OS security and limits:** firewall prompts, download/publisher warnings, background services, real-time antivirus scanning on databases.
- **Networking basics:** port forwarding, TCP vs. UDP, `0.0.0.0`, peer-to-peer discovery.
- **Good security practice:** strong passwords, keeping a web UI off the internet, what a VPN does and doesn't hide, API key safety, backups and updates.

Explain only the items the project actually involves; `references/concepts.md` holds ready explanations.

### What follows for the writing
- Every step matches what the reader can do; anything else gets an exact instruction or a one-sentence explanation first.
- Every choice shows the recommended, safe answer first (`CHOICE_RECOMMENDED`).
- Every unfamiliar concept gets one sentence inline and a `<details>` block (or glossary link in `user-guide`) for the rest (`BACKGROUND_LONG`).
- When a step needs a terminal command, state the exact place to run it (`COMMAND_WHERE`).
