# Workplace → a visual agentic house

E.L.Y has a section called Workplace. It should be a visual agentic house — a
place where I can see every character: Ely walking around, and my agents living
in rooms, each one visibly doing what it's actually doing.

There is an old branch, `workplace-FAILED-2026-12-18` (commit 3eccbe2), made by a
shitty AI. Don't build on it or trust its decisions. It exists only so you can
see what was tried and where it broke. For the record: that attempt did not build
anything of E.L.Y's own — it copied a third-party pixel-office app (Munder
Difflin) into the source tree, bundled it, and recoloured it to look like ours.
That is exactly what must not happen again. If any of that app's code is already
sitting in the tree, delete it rather than adapting it.

Leftovers from that attempt to clear out:
- R:\Apps\ELY\workplace\ (untracked node_modules + out, ~34 MB, not referenced
  by main)
- the `workplace-FAILED-2026-12-18` branch on GitHub, once you've had a look

Start from `main` (acac4ee) on a new branch. Use whatever language, engine and
structure you think is best. Everything the section can do today should still
work. Make it look and feel coherent, then show me it working.
