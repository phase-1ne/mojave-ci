# Target architecture

The goal is a modular monolith. Keep related code in a module and use
separate crates where useful. Clear boundaries make it easier to maintain
one part of the engine or reuse it in another project.

```text
                  Platform and application
                  startup, input, scheduling
                             |
             +---------------+---------------+
             |               |               |
        Simulation      Presentation     Compatibility
        world, rules    render, audio    formats, mods
             |               |               |
             +---------------+---------------+
                             |
                    Shared contracts
              IDs, events, snapshots, time
```

- The application wires the modules together. Each module depends only on
  the contracts it uses. Contracts depend on no subsystem.
- Simulation owns authoritative state. Legacy data widths stay at format and
  compatibility boundaries.
- Parallel work preserves simulation timing, script order and quest outcomes.
- Script extender support is part of MCI 1.0. The experimental mode loads the player's own
  xNVSE and plugins. It's off by default and stays separate from default gameplay.

## Decisions

| ID | Decision | Reason |
| --- | --- | --- |
| 001 | Modular monolith | For Project Purity (MCI 1.0), keep modules easy to test and reuse while shipping one application. Let players use their own xNVSE and plugins without bundling them. |
| 002 | Native 64-bit runtime | Separate live memory ownership from legacy data formats. |
| 003 | One default experience | Project Purity aims to match vanilla New Vegas in MCI 1.0 so players and contributors have one reference for compatibility tests. |
| 004 | Continue the nv-rs conversion | Build on existing code, as the [Continuity principle](README.md#project-principles) requires. |
