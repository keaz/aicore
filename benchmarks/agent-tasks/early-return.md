# Read a file with several ways out

## Task

Write `read_total`. It reads a file with one number in each line and returns the
sum. When the file cannot be opened, the result is `Err("no file")`. When a line is
no number, it is `Err("not a number: TEXT")`, with the text of the first such line.

- `open_read(path)` returns `Result[FileHandle, FsError]`.
- `file_read_line(file)` returns `Result[Option[String], FsError]`, with `None` at
  the end of the file. Treat an error of it as the end of the file.
- `string.parse_int(text)` returns `Result[Int, String]`, and `string.trim(text)`
  returns the text without spaces and line breaks at its ends.

With the `main` of the start file, the program prints:

```text
42
```

## Start

```liyana
import std.fs;
import std.io;
import std.string;

fn read_total(path: String) -> Result[Int, String] effects { fs } capabilities { fs } {
    // Write this function.
}

// ---- The end of your code. The check puts other code below this line. ----

fn try_it() -> Result[(), FsError] effects { io, fs } capabilities { io, fs } {
    let path = temp_file("numbers")?;
    write_text(path, "40\n2\n")?;
    match read_total(path) {
        Ok(total) => println_int(total),
        Err(text) => println_str(text),
    };
    delete(path)?;
    Ok(())
}

fn main() -> Int effects { io, fs } capabilities { io, fs } {
    match try_it() { Ok(_) => 0, Err(_) => 1 }
}
```

## Check

```liyana
import std.fs;
import std.io;

fn try_it() -> Result[(), FsError] effects { io, fs } capabilities { io, fs } {
    let path = temp_file("numbers")?;
    write_text(path, "1\n x \n2\ny\n")?;
    match read_total(path) {
        Ok(total) => println_int(total),
        Err(text) => println_str(text),
    };
    // More files than a process can have open at the same time.
    let mut errors = 0;
    for _ in 0..3000 {
        errors = match read_total(path) { Ok(_) => errors, Err(_) => errors + 1 };
    };
    println_int(errors);
    write_text(path, "5\n-7\n")?;
    match read_total(path) {
        Ok(total) => println_int(total),
        Err(text) => println_str(text),
    };
    match read_total("/no/such/file") {
        Ok(total) => println_int(total),
        Err(text) => println_str(text),
    };
    delete(path)?;
    Ok(())
}

fn main() -> Int effects { io, fs } capabilities { io, fs } {
    match try_it() { Ok(_) => 0, Err(_) => 1 }
}
```

## Output

```text
not a number: x
3000
-2
no file
```

## Answer

```liyana
import std.fs;
import std.io;
import std.string;

fn read_total(path: String) -> Result[Int, String] effects { fs } capabilities { fs } {
    let file = match open_read(path) {
        Ok(file) => file,
        Err(_) => { return Err("no file"); },
    };
    let mut total = 0;
    while let Ok(Some(line)) = file_read_line(file) {
        match string.parse_int(string.trim(line)) {
            Ok(number) => { total = total + number; },
            Err(_) => { return Err(f"not a number: {string.trim(line)}"); },
        };
    };
    Ok(total)
}
```

## Mistake

```liyana E1277
import std.fs;
import std.io;
import std.string;

fn read_total(path: String) -> Result[Int, String] effects { fs } capabilities { fs } {
    let file = match open_read(path) {
        Ok(file) => file,
        Err(_) => { return Err("no file"); },
    };
    let mut total = 0;
    while let Ok(Some(line)) = file_read_line(file) {
        match string.parse_int(string.trim(line)) {
            Ok(number) => { total = total + number; },
            Err(_) => { return Err(f"not a number: {string.trim(line)}"); },
        };
    };
    file_close(file);
    let rest = file_read_line(file);
    Ok(total)
}
```
