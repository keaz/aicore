- The type arguments in `Wrap::[Int](value)` count for a tuple struct and a newtype. The compiler ignored them, so `Wrap::[Int]("x")` was accepted and gave a `Wrap[String]`.
| `Wrap::[Int]("x")` for a tuple struct `Wrap[T](T)` is `E1226`, and a wrong number of type arguments is `E1312`. | Write the type that the value has, or leave the type arguments out. |
