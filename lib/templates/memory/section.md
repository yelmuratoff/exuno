## Project Memory

This project keeps agent memory in `{dir}/`, committed with the code and read by every agent and teammate. Your tool's own memory stays on one machine, so a project fact saved only there is lost to everyone else.

- Read `{dir}/{index}` when a task starts; open a note when its index line bears on the task.
- Save to `{dir}/` what a later session needs and the code, git history, and instructions cannot show: decisions and their reasons, ongoing work and its state, deadlines and follow-ups, where outside resources live.
- Keep personal notes in your tool's own memory: the user's role and preferences, and corrections to how you work.
- Write one fact per file, named in kebab-case, starting with frontmatter that sets `name`, a one-line `description`, and `type` ({types}). `exuno sync` lists every note in `{dir}/{index}` from that frontmatter, so leave the index to it.
- Update or delete a note that turns out wrong or finished instead of adding one that contradicts it, and write dates as absolute dates.
- Leave secrets and credentials out of memory; the store is committed.
- Put a rule every session must follow among the project's synced rules instead, where it is reviewed and loaded as an instruction.
