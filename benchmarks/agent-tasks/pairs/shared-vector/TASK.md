# Close a sprint without changing the past

A board has a list of cards, and a history has the lists of earlier sprints. A saved list shares its storage with the board until one of them changes. Add the end of a sprint:

- The new function `raise_open` of the module `cards` adds `step` to the points of each card that is not done. It changes the board of its caller.
- The new function `close` of the module `sprint` saves the cards of the board in the history as they are, and then raises the open cards by 1. It changes the board and the history of its caller.
- A list in the history never changes afterwards.
- `raise_open` does not copy the list when nothing else uses it.
- `main` closes the sprint two times before it prints the history. The rest of `main` stays as it is.
