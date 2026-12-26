# A wrong price at a limit

A customer used exactly 100 units and paid the price for heavy use. The contract says: up to and including 100 units a month costs 500 cents, and every month with more units costs 900 cents.

- Find the mistake and repair it.
- The test `a_small_month_costs_the_small_price` did not find the mistake. Change this test, so that it fails with the old code and passes with the new one.
- The tests call only functions that the project has today, because the test must also build with the old code.
