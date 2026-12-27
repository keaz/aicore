# Take a permission away, and give another one

The module `quote` reads the file with the prices again for each line of a quote. A calculation must not depend on files.

- `quote.total` and `quote.text` get the prices from their caller. They use no files, also not through another function.
- `main` loads the prices once.
- The new function `save` of the module `archive` writes `text` to the file `file_name(number)` in `folder`. It makes the folder when it is missing. A file that is there already gets the new text. It returns whether the text is in the file, so it returns `false` when the folder cannot be made.
- `main` saves the text of its quote with the number 7 in the folder `out`. At the end it prints one more line: `saved yes` or `saved no`.
