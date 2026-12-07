# wordstat

Counts the lines, words, and characters of a text, read from a file or from
standard input.

    wordstat notes.txt
    cat notes.txt | wordstat --top 3

`--top N` also prints the N most frequent words.
