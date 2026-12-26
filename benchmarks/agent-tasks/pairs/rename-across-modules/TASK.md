# Rename a function and a field

The module `stock` has two names that people read wrongly:

- Rename its function `count` to `available`.
- Rename the field `amount` of its type `Item` to `on_hand`.

Change every use of the two names, also in the tests. Do not keep the old names next to the new ones.

Nothing else changes:

- The function `count` of the module `orders` and the field `amount` of `Order` keep their names.
- The program prints the same text as before. Another program reads it.
