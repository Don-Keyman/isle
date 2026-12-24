# Contributing

- [docs/DEVELOPING.md](docs/DEVELOPING.md) says how to build, test and look at the island, and how to keep a test
  from changing the PC it runs on. [docs/DESIGN.md](docs/DESIGN.md) says what the island is meant to be, and
  [docs/MODULES.md](docs/MODULES.md) how to write a module. [docs/BACKLOG.md](docs/BACKLOG.md) lists what is open.
- For anything larger than a fix, open an issue first.
- Build each thing the simplest way that fully works: no options nobody asked for, and no new dependency for a few
  lines. Comment only the why. A known shortcut gets `// shortcut: <the limit>, <when to upgrade>`.
- New logic comes with a test where a test can run. Say in the pull request what you ran, and what you could not try.
- What people read, in the island and in the documents, is plain sentence case.
- Report a security problem as [SECURITY.md](SECURITY.md) says. By contributing you agree that your work is under the
  [MIT License](LICENSE).
