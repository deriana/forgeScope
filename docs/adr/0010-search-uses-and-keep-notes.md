# 0010: Search uses on demand, and keep notes in separate files

Status: accepted, 2026-12-28

## Context

Following calls leads from a function to the ones it needs. People usually start at the other end:
they see a message and want the code that shows it. They also need to write down what they have
understood, as most programs come without names.

Other tools analyze the whole file first and save the result in a database. That takes minutes for
a file such as `chrome.dll`, with 300 MB and 630,000 functions.

## Decision

- **Nothing is analyzed in advance.** A search compares every four bytes of the code with the
  position that is wanted, and only decodes functions with a match. This takes less than a second
  for `chrome.dll`.
- A text is a guess: at least five readable characters, three of them letters or digits, outside of
  the code. Both UTF-8 and UTF-16 are found.
- Rust programs put texts next to each other without a mark in between. In a long row, the uses
  decide where the text begins that was found.
- **Notes are in a JSON file for each build**, next to the recordings. Its name contains a number
  that is calculated from the whole program, because an update moves the functions.
- A file with notes that cannot be read is never replaced.

## Consequences

- Positions that are calculated while the program runs are not found. This includes the methods of
  C++ objects, which only show up as an entry in a table.
- Texts in resources have no uses, as code finds them by their number.
- Texts in other alphabets than the Latin one are missing.
- After an update of the program, the notes are still there but belong to the old build. Moving
  them to the new one would need a comparison of the functions.
- 32-bit programs have no list of functions, so their code is decoded from the start of the
  section. Data in between can hide some uses. The texts are not shown next to their code.
