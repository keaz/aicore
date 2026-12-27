- An error of `std.json` says where it is, such as `notes[2].title` ([errors](../docs/reference/json.md#reading)).
| Six variants of `JsonError` have the path of the error as a value. | `aic check` names each place and says what to write. `aic diag apply-fixes` corrects most patterns ([guide](../docs/json-migration.md#an-error-says-where-it-is)). |
