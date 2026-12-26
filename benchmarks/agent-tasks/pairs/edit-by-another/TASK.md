# A surcharge for heavy parcels

A parcel that weighs more than 20000 g needs two people. It costs 900 cents more than today, and its label says so.

- The new function `is_heavy` of the module `parcel` says whether a parcel weighs more than 20000 g.
- The new function `heavy_fee` of the module `fees` returns 900 for a heavy parcel, and 0 for every other one. `fees.price` adds it.
- The line of a heavy parcel ends with `, two people`.
- Add a test `a_heavy_parcel_costs_more` to the file with the tests of the fees.

Nothing else about the prices changes by this task.
