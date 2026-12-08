# wordstat

Counts the lines, words, and characters of a text, read from a file or from
standard input.

    wordstat notes.txt
    cat notes.txt | wordstat --top 3

## Flags

- `--top N`: also print the N most frequent words.
- `--json`: print the counts as one JSON object with the keys `lines`,
  `words`, and `chars`.
