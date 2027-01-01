# Write a file through helper functions

## Task

Write two functions:

- `write_line` writes the text and a line break to the file. Use
  `file_write_str(file, text)`, which returns `Result[Bool, FsError]`.
- `write_report` opens the file with `open_write(path)`, which returns
  `Result[FileHandle, FsError]`, and writes the line `begin`, each of the lines,
  and the line `end`, all with `write_line`. It returns how many lines it wrote,
  with `begin` and `end`. An error of any step is the result.

With the `main` of the start file, the program prints:

```text
4
begin
red
blue
end
```

## Start

```liyana
import std.fs;
import std.io;
import std.traits;
import std.vec;

fn write_line(file: FileHandle, text: String) -> Result[Bool, FsError] effects { fs } capabilities { fs } {
    // Write this function.
}

fn write_report(path: String, lines: Vec[String]) -> Result[Int, FsError] effects { fs } capabilities { fs } {
    // Write this function.
}

// ---- The end of your code. The check puts other code below this line. ----

fn try_it() -> Result[(), FsError] effects { io, fs } capabilities { io, fs } {
    let path = temp_file("report")?;
    println_int(write_report(path, ["red", "blue"])?);
    print_str(read_text(path)?);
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
import std.traits;
import std.vec;

fn try_it() -> Result[(), FsError] effects { io, fs } capabilities { io, fs } {
    let path = temp_file("report")?;
    let mut written = 0;
    // More files than a process can have open at the same time.
    for i in 0..3000 {
        written = written + write_report(path, [f"line {i}", ""])?;
    };
    println_int(written);
    print_str(read_text(path)?);
    println_int(write_report(path, [])?);
    print_str(read_text(path)?);
    delete(path)?;
    match write_report("/no/such/folder/file", ["a"]) {
        Ok(_) => println_str("written"),
        Err(NotFound) => println_str("not found"),
        Err(_) => println_str("other error"),
    };
    Ok(())
}

fn main() -> Int effects { io, fs } capabilities { io, fs } {
    match try_it() { Ok(_) => 0, Err(_) => 1 }
}
```

## Output

```text
12000
begin
line 2999

end
2
begin
end
not found
```

## Answer

```liyana
import std.fs;
import std.io;
import std.traits;
import std.vec;

fn write_line(file: FileHandle, text: String) -> Result[Bool, FsError] effects { fs } capabilities { fs } {
    file_write_str(file, f"{text}\n")
}

fn write_report(path: String, lines: Vec[String]) -> Result[Int, FsError] effects { fs } capabilities { fs } {
    let file = open_write(path)?;
    write_line(file, "begin")?;
    for line in lines {
        write_line(file, line)?;
    };
    write_line(file, "end")?;
    Ok(vec.vec_len(lines) + 2)
}
```

## Mistake

```liyana E1277
import std.fs;
import std.io;
import std.traits;
import std.vec;

fn write_line(file: FileHandle, text: String) -> Result[Bool, FsError] effects { fs } capabilities { fs } {
    file_write_str(file, f"{text}\n")?;
    file_close(file)
}

fn write_report(path: String, lines: Vec[String]) -> Result[Int, FsError] effects { fs } capabilities { fs } {
    let file = open_write(path)?;
    write_line(file, "begin")?;
    for line in lines {
        write_line(file, line)?;
    };
    write_line(file, "end")?;
    Ok(vec.vec_len(lines) + 2)
}
```
