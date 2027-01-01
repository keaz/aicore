/*
 * The file and the line of each call in the trace of a panic.
 *
 * Only a build with `--debug-info` has this part. The program reads the line table of
 * its own debug information: on Linux from the program, on macOS from `<program>.dSYM`
 * next to it. It starts no other program, because `addr2line` and `atos`
 * can be missing, and a program that panics must not run what `PATH` names.
 *
 * The file can be missing, cut, changed or from another build. So every read checks the
 * size, the amount of memory has a limit, and nothing is mapped, because a mapped file
 * that gets shorter sends a signal. When something does not fit, a frame has no line, and
 * the panic goes on as without this part. It never runs in a signal handler.
 */
#if defined(AIC_RT_TRACE_LINES) && (defined(__APPLE__) || defined(__linux__))
#define AIC_RT_TRACE_READER 1

#ifdef __APPLE__
#include <mach-o/dyld.h>
#include <mach-o/loader.h>
#else
#include <elf.h>
#include <link.h>
#endif

#define AIC_RT_TRACE_FRAMES 64
#define AIC_RT_TRACE_TEXT 512
/* For all parts of the file together. */
#define AIC_RT_TRACE_MAX_BYTES ((size_t)128 * 1024 * 1024)
#define AIC_RT_TRACE_MAX_TABLE ((size_t)4 * 1024 * 1024)

/* `liyana build` makes this table: the hash of each whole path, and the path to show. The
 * last entry has no path. */
typedef struct {
    uint64_t hash;
    const char* shown;
} AicRtTraceFile;
extern const AicRtTraceFile aic_rt_trace_files[];

typedef struct {
    /* The address in the file of the program, 0 when the frame is not in it. */
    uint64_t address;
    uint64_t line;
    uint64_t column;
    uint64_t file;
    int found;
    char path[AIC_RT_TRACE_TEXT];
    char name[AIC_RT_TRACE_TEXT];
} AicRtTraceFrame;

/* A part of the file in memory. */
typedef struct {
    unsigned char* at;
    size_t size;
} AicRtTracePart;

typedef struct {
    AicRtTracePart lines;
    AicRtTracePart line_strings;
    AicRtTracePart symbols;
    AicRtTracePart symbol_names;
    size_t budget;
} AicRtTraceParts;

/* Reads numbers. After a read past the end, `failed` is set and each read gives 0. */
typedef struct {
    const unsigned char* at;
    const unsigned char* end;
    int failed;
} AicRtTraceBytes;

static uint64_t aic_rt_trace_number(AicRtTraceBytes* bytes, size_t size) {
    if (bytes->failed || (size_t)(bytes->end - bytes->at) < size) {
        bytes->failed = 1;
        return 0;
    }
    uint64_t value = 0;
    /* All supported systems have little-endian processors. */
    memcpy(&value, bytes->at, size);
    bytes->at += size;
    return value;
}

static void aic_rt_trace_skip(AicRtTraceBytes* bytes, uint64_t size) {
    if (bytes->failed || (uint64_t)(bytes->end - bytes->at) < size) {
        bytes->failed = 1;
        return;
    }
    bytes->at += size;
}

static uint64_t aic_rt_trace_uleb(AicRtTraceBytes* bytes) {
    uint64_t value = 0;
    for (unsigned shift = 0;; shift += 7) {
        uint64_t byte = aic_rt_trace_number(bytes, 1);
        if (shift < 64) {
            value |= (byte & 0x7f) << shift;
        }
        if ((byte & 0x80) == 0) {
            return value;
        }
    }
}

/* The bits of a signed number. */
static uint64_t aic_rt_trace_sleb(AicRtTraceBytes* bytes) {
    uint64_t value = 0;
    unsigned shift = 0;
    uint64_t byte;
    do {
        byte = aic_rt_trace_number(bytes, 1);
        if (shift < 64) {
            value |= (byte & 0x7f) << shift;
        }
        shift += 7;
    } while ((byte & 0x80) != 0);
    if (shift < 64 && (byte & 0x40) != 0) {
        value |= ~(uint64_t)0 << shift;
    }
    return value;
}

/* A text up to its zero byte, or NULL. */
static const char* aic_rt_trace_text(AicRtTraceBytes* bytes) {
    size_t rest = bytes->failed ? 0 : (size_t)(bytes->end - bytes->at);
    const unsigned char* end = rest == 0 ? NULL : memchr(bytes->at, 0, rest);
    if (end == NULL) {
        bytes->failed = 1;
        return NULL;
    }
    const char* text = (const char*)bytes->at;
    bytes->at = end + 1;
    return text;
}

static const char* aic_rt_trace_text_at(const AicRtTracePart* part, uint64_t offset) {
    if (offset >= part->size) {
        return NULL;
    }
    AicRtTraceBytes bytes = {part->at + offset, part->at + part->size, 0};
    return aic_rt_trace_text(&bytes);
}

/* Reads `size` bytes of the file into memory. An empty part stands for a failure. */
static AicRtTracePart aic_rt_trace_read(int fd, uint64_t offset, uint64_t size, size_t* budget) {
    AicRtTracePart part = {NULL, 0};
    if (size == 0 || size > *budget || offset > (uint64_t)INT64_MAX - size) {
        return part;
    }
    unsigned char* at = (unsigned char*)aic_rt_sys_try_malloc((size_t)size);
    if (at == NULL) {
        return part;
    }
    size_t done = 0;
    while (done < size) {
        ssize_t count = pread(fd, at + done, (size_t)size - done, (off_t)(offset + done));
        if (count < 0 && errno == EINTR) {
            continue;
        }
        if (count <= 0) {
            aic_rt_sys_free(at);
            return part;
        }
        done += (size_t)count;
    }
    *budget -= (size_t)size;
    part.at = at;
    part.size = (size_t)size;
    return part;
}

/* The header of a program for the lines of one file of code. */
typedef struct {
    AicRtTraceBytes tables;
    int is_64_bit;
} AicRtTraceUnit;

static const char* aic_rt_trace_form_text(
    AicRtTraceBytes* bytes, const AicRtTraceUnit* unit, const AicRtTraceParts* parts, uint64_t form
) {
    switch (form) {
        case 0x08: /* DW_FORM_string */
            return aic_rt_trace_text(bytes);
        case 0x1f: /* DW_FORM_line_strp */
            return aic_rt_trace_text_at(
                &parts->line_strings, aic_rt_trace_number(bytes, unit->is_64_bit ? 8 : 4)
            );
        default:
            bytes->failed = 1;
            return NULL;
    }
}

static uint64_t aic_rt_trace_form_number(AicRtTraceBytes* bytes, uint64_t form) {
    switch (form) {
        case 0x0b: /* DW_FORM_data1 */
            return aic_rt_trace_number(bytes, 1);
        case 0x05: /* DW_FORM_data2 */
            return aic_rt_trace_number(bytes, 2);
        case 0x06: /* DW_FORM_data4 */
            return aic_rt_trace_number(bytes, 4);
        case 0x07: /* DW_FORM_data8 */
            return aic_rt_trace_number(bytes, 8);
        case 0x0f: /* DW_FORM_udata */
            return aic_rt_trace_uleb(bytes);
        case 0x1e: /* DW_FORM_data16 */
            aic_rt_trace_skip(bytes, 16);
            return 0;
        case 0x09: /* DW_FORM_block */
            aic_rt_trace_skip(bytes, aic_rt_trace_uleb(bytes));
            return 0;
        default:
            bytes->failed = 1;
            return 0;
    }
}

/* Reads a table of folders or files up to the entry `wanted`, or whole when
 * the table has fewer. Returns whether the entry is there. */
static int aic_rt_trace_entry(
    AicRtTraceBytes* bytes,
    const AicRtTraceUnit* unit,
    const AicRtTraceParts* parts,
    uint64_t wanted,
    const char** name,
    uint64_t* folder
) {
    uint64_t kinds[16];
    uint64_t forms[16];
    size_t formats = (size_t)aic_rt_trace_number(bytes, 1);
    if (formats > 16) {
        return 0;
    }
    for (size_t i = 0; i < formats; ++i) {
        kinds[i] = aic_rt_trace_uleb(bytes);
        forms[i] = aic_rt_trace_uleb(bytes);
    }
    uint64_t count = aic_rt_trace_uleb(bytes);
    if (formats == 0 && count != 0) {
        return 0;
    }
    for (uint64_t entry = 0; entry < count && !bytes->failed; ++entry) {
        const char* text = NULL;
        uint64_t index = 0;
        for (size_t i = 0; i < formats; ++i) {
            if (kinds[i] == 1) { /* DW_LNCT_path */
                text = aic_rt_trace_form_text(bytes, unit, parts, forms[i]);
            } else if (forms[i] == 0x08 || forms[i] == 0x1f) {
                (void)aic_rt_trace_form_text(bytes, unit, parts, forms[i]);
            } else {
                uint64_t number = aic_rt_trace_form_number(bytes, forms[i]);
                index = kinds[i] == 2 ? number : index; /* DW_LNCT_directory_index */
            }
        }
        if (entry == wanted && !bytes->failed) {
            *name = text;
            *folder = index;
            return 1;
        }
    }
    return 0;
}

/* The folder and the name of the file `wanted`. */
static int aic_rt_trace_file_of(
    const AicRtTraceUnit* unit,
    const AicRtTraceParts* parts,
    uint64_t wanted,
    const char** folder,
    const char** name
) {
    AicRtTraceBytes bytes = unit->tables;
    uint64_t folder_index = 0;
    uint64_t unused = 0;
    *folder = NULL;
    *name = NULL;
    const char* text = NULL;
    (void)aic_rt_trace_entry(&bytes, unit, parts, UINT64_MAX, &text, &unused);
    if (!aic_rt_trace_entry(&bytes, unit, parts, wanted, name, &folder_index)) {
        return 0;
    }
    bytes = unit->tables;
    return *name != NULL &&
        aic_rt_trace_entry(&bytes, unit, parts, folder_index, folder, &unused) &&
        *folder != NULL;
}

/* The same hash as in `panic_place.rs`. */
static uint64_t aic_rt_trace_hash(uint64_t hash, const char* text) {
    for (; *text != '\0'; ++text) {
        hash = (hash ^ (unsigned char)*text) * UINT64_C(0x100000001b3);
    }
    return hash;
}

/* The path to show for a file of the source. Files of the runtime have none. */
static const char* aic_rt_trace_shown_path(const char* folder, const char* name) {
    uint64_t hash = aic_rt_trace_hash(UINT64_C(0xcbf29ce484222325), folder);
    hash = aic_rt_trace_hash(aic_rt_trace_hash(hash, "/"), name);
    for (const AicRtTraceFile* file = aic_rt_trace_files; file->shown != NULL; ++file) {
        if (file->hash == hash) {
            return file->shown;
        }
    }
    return NULL;
}

typedef struct {
    uint64_t address;
    uint64_t file;
    uint64_t line;
    uint64_t column;
} AicRtTraceRow;

/* The code from the row `row` up to `end` has the place of the row. */
static void aic_rt_trace_use_row(
    const AicRtTraceRow* row, uint64_t end, AicRtTraceFrame* frames, int count
) {
    for (int i = 0; i < count; ++i) {
        AicRtTraceFrame* frame = &frames[i];
        if (frame->address != 0 && frame->address >= row->address && frame->address < end) {
            /* Code that the compiler added has the line 0. */
            frame->found = row->line != 0;
            frame->file = row->file;
            frame->line = row->line;
            frame->column = row->column;
        }
    }
}

/* Runs the program of one unit. Finds the numbers of the files and the lines. */
static void aic_rt_trace_run_unit(
    AicRtTraceBytes* bytes,
    AicRtTraceUnit* unit,
    AicRtTraceFrame* frames,
    int count
) {
    aic_rt_trace_skip(bytes, 2); /* the sizes of an address and of a selector */
    uint64_t header_size = aic_rt_trace_number(bytes, unit->is_64_bit ? 8 : 4);
    AicRtTraceBytes program = *bytes;
    aic_rt_trace_skip(&program, header_size);
    uint64_t min_instruction = aic_rt_trace_number(bytes, 1);
    aic_rt_trace_skip(bytes, 2); /* for other processors, and the first `is_stmt` */
    int8_t line_base = (int8_t)aic_rt_trace_number(bytes, 1);
    uint64_t line_range = aic_rt_trace_number(bytes, 1);
    uint64_t opcode_base = aic_rt_trace_number(bytes, 1);
    const unsigned char* operand_counts = bytes->at;
    aic_rt_trace_skip(bytes, opcode_base == 0 ? 0 : opcode_base - 1);
    if (bytes->failed || program.failed || line_range == 0 || opcode_base == 0) {
        return;
    }
    unit->tables = *bytes;
    unit->tables.end = program.at;
    if (unit->tables.at > unit->tables.end) {
        return;
    }

    const AicRtTraceRow start = {0, 1, 1, 0};
    AicRtTraceRow row = start;
    AicRtTraceRow last = start;
    int has_last = 0;
    /* The linker gives code that it left out the address 0. */
    int is_real = 0;
    while (program.at < program.end && !program.failed) {
        uint64_t opcode = aic_rt_trace_number(&program, 1);
        int is_row = 0;
        int is_end = 0;
        if (opcode >= opcode_base) {
            uint64_t step = opcode - opcode_base;
            row.address += step / line_range * min_instruction;
            row.line += (uint64_t)(int64_t)line_base + step % line_range;
            is_row = 1;
        } else if (opcode == 0) {
            uint64_t size = aic_rt_trace_uleb(&program);
            AicRtTraceBytes operands = program;
            aic_rt_trace_skip(&program, size);
            if (program.failed || size == 0) {
                return;
            }
            operands.end = program.at;
            uint64_t kind = aic_rt_trace_number(&operands, 1);
            if (kind == 1) { /* DW_LNE_end_sequence */
                is_row = 1;
                is_end = 1;
            } else if (kind == 2) { /* DW_LNE_set_address */
                if (size != 9 && size != 5) {
                    return;
                }
                row.address = aic_rt_trace_number(&operands, (size_t)size - 1);
                is_real = row.address != 0;
            }
        } else {
            switch (opcode) {
                case 1: /* DW_LNS_copy */
                    is_row = 1;
                    break;
                case 2: /* DW_LNS_advance_pc */
                    row.address += aic_rt_trace_uleb(&program) * min_instruction;
                    break;
                case 3: /* DW_LNS_advance_line */
                    row.line += aic_rt_trace_sleb(&program);
                    break;
                case 4: /* DW_LNS_set_file */
                    row.file = aic_rt_trace_uleb(&program);
                    break;
                case 5: /* DW_LNS_set_column */
                    row.column = aic_rt_trace_uleb(&program);
                    break;
                case 8: /* DW_LNS_const_add_pc */
                    row.address += (255 - opcode_base) / line_range * min_instruction;
                    break;
                case 9: /* DW_LNS_fixed_advance_pc */
                    row.address += aic_rt_trace_number(&program, 2);
                    break;
                default:
                    for (unsigned i = 0; i < operand_counts[opcode - 1]; ++i) {
                        (void)aic_rt_trace_uleb(&program);
                    }
                    break;
            }
        }
        if (!is_row) {
            continue;
        }
        if (has_last && is_real && row.address > last.address) {
            aic_rt_trace_use_row(&last, row.address, frames, count);
        }
        last = row;
        has_last = !is_end;
        if (is_end) {
            row = start;
            last = start;
            is_real = 0;
        }
    }
}

static void aic_rt_trace_find_lines(
    const AicRtTraceParts* parts, AicRtTraceFrame* frames, int count
) {
    AicRtTraceBytes all = {parts->lines.at, parts->lines.at + parts->lines.size, 0};
    while (all.at < all.end && !all.failed) {
        AicRtTraceUnit unit;
        memset(&unit, 0, sizeof(unit));
        uint64_t size = aic_rt_trace_number(&all, 4);
        if (size == 0xffffffffu) {
            unit.is_64_bit = 1;
            size = aic_rt_trace_number(&all, 8);
        }
        AicRtTraceBytes bytes = all;
        aic_rt_trace_skip(&all, size);
        if (all.failed) {
            return;
        }
        bytes.end = all.at;
        /* `liyana build` writes DWARF 5. A unit of C code can have an older version. */
        if (aic_rt_trace_number(&bytes, 2) != 5) {
            continue;
        }
        for (int i = 0; i < count; ++i) {
            frames[i].found = 0;
        }
        aic_rt_trace_run_unit(&bytes, &unit, frames, count);
        for (int i = 0; i < count; ++i) {
            AicRtTraceFrame* frame = &frames[i];
            const char* folder;
            const char* name;
            if (!frame->found ||
                !aic_rt_trace_file_of(&unit, parts, frame->file, &folder, &name)) {
                continue;
            }
            const char* shown = aic_rt_trace_shown_path(folder, name);
            if (shown != NULL) {
                (void)snprintf(
                    frame->path,
                    sizeof(frame->path),
                    "%s:%" PRIu64 ":%" PRIu64,
                    shown,
                    frame->line,
                    frame->column
                );
            }
        }
    }
}

#ifdef __APPLE__
static int aic_rt_trace_uuid(const unsigned char* commands, size_t size, unsigned char uuid[16]) {
    AicRtTraceBytes bytes = {commands, commands + size, 0};
    while (bytes.at < bytes.end) {
        AicRtTraceBytes command = bytes;
        uint64_t kind = aic_rt_trace_number(&command, 4);
        uint64_t length = aic_rt_trace_number(&command, 4);
        aic_rt_trace_skip(&bytes, length);
        if (command.failed || bytes.failed || length < 8) {
            return 0;
        }
        if (kind == LC_UUID && length >= 24) {
            memcpy(uuid, command.at, 16);
            return 1;
        }
    }
    return 0;
}

static AicRtTracePart aic_rt_trace_section(
    int fd, const AicRtTracePart* commands, const char* wanted, size_t* budget
) {
    AicRtTraceBytes bytes = {commands->at, commands->at + commands->size, 0};
    AicRtTracePart none = {NULL, 0};
    while (bytes.at < bytes.end) {
        const unsigned char* start = bytes.at;
        AicRtTraceBytes command = bytes;
        uint64_t kind = aic_rt_trace_number(&command, 4);
        uint64_t length = aic_rt_trace_number(&command, 4);
        aic_rt_trace_skip(&bytes, length);
        if (command.failed || bytes.failed || length < 8) {
            return none;
        }
        struct segment_command_64 segment;
        if (kind != LC_SEGMENT_64 || length < sizeof(segment)) {
            continue;
        }
        memcpy(&segment, start, sizeof(segment));
        size_t count = (length - sizeof(segment)) / sizeof(struct section_64);
        for (size_t i = 0; i < count && i < segment.nsects; ++i) {
            struct section_64 section;
            memcpy(&section, start + sizeof(segment) + i * sizeof(section), sizeof(section));
            if (strncmp(section.sectname, wanted, sizeof(section.sectname)) == 0) {
                return aic_rt_trace_read(fd, section.offset, section.size, budget);
            }
        }
    }
    return none;
}

/* Finds the program in memory. Returns 0 when the file with the lines is another one. */
static int aic_rt_trace_load(
    void* const* returns, AicRtTraceFrame* frames, int count, AicRtTraceParts* parts
) {
    const struct mach_header_64* header = NULL;
    intptr_t slide = 0;
    for (uint32_t i = 0; i < _dyld_image_count(); ++i) {
        const struct mach_header* image = _dyld_get_image_header(i);
        if (image != NULL && image->magic == MH_MAGIC_64 && image->filetype == MH_EXECUTE) {
            header = (const struct mach_header_64*)image;
            slide = _dyld_get_image_vmaddr_slide(i);
            break;
        }
    }
    char path[PATH_MAX];
    char real[PATH_MAX];
    uint32_t path_size = sizeof(path);
    if (header == NULL || _NSGetExecutablePath(path, &path_size) != 0 ||
        realpath(path, real) == NULL) {
        return 0;
    }
    const unsigned char* commands = (const unsigned char*)(header + 1);
    unsigned char own_uuid[16];
    if (!aic_rt_trace_uuid(commands, header->sizeofcmds, own_uuid)) {
        return 0;
    }
    uint64_t start = 0;
    uint64_t size = 0;
    const unsigned char* at = commands;
    for (uint32_t i = 0; i < header->ncmds; ++i) {
        const struct load_command* command = (const struct load_command*)at;
        const struct segment_command_64* segment = (const struct segment_command_64*)at;
        if (command->cmd == LC_SEGMENT_64 && strcmp(segment->segname, SEG_TEXT) == 0) {
            start = segment->vmaddr;
            size = segment->vmsize;
        }
        at += command->cmdsize;
    }
    for (int i = 0; i < count; ++i) {
        uint64_t address = (uint64_t)(uintptr_t)returns[i] - 1 - (uint64_t)slide;
        frames[i].address = address >= start && address - start < size ? address : 0;
    }

    const char* name = strrchr(real, '/');
    name = name == NULL ? real : name + 1;
    char symbols[PATH_MAX * 2];
    int length = snprintf(
        symbols, sizeof(symbols), "%s.dSYM/Contents/Resources/DWARF/%s", real, name
    );
    if (length < 0 || (size_t)length >= sizeof(symbols)) {
        return 0;
    }
    int fd = open(symbols, O_RDONLY | O_CLOEXEC | O_NONBLOCK);
    if (fd < 0) {
        return 0;
    }
    int is_same = 0;
    struct mach_header_64 found;
    AicRtTracePart first = aic_rt_trace_read(fd, 0, sizeof(found), &parts->budget);
    if (first.at != NULL) {
        memcpy(&found, first.at, sizeof(found));
        if (found.magic == MH_MAGIC_64 && found.sizeofcmds <= AIC_RT_TRACE_MAX_TABLE) {
            AicRtTracePart table =
                aic_rt_trace_read(fd, sizeof(found), found.sizeofcmds, &parts->budget);
            unsigned char uuid[16];
            is_same = table.at != NULL && aic_rt_trace_uuid(table.at, table.size, uuid) &&
                memcmp(uuid, own_uuid, sizeof(uuid)) == 0;
            if (is_same) {
                size_t* budget = &parts->budget;
                parts->lines = aic_rt_trace_section(fd, &table, "__debug_line", budget);
                parts->line_strings =
                    aic_rt_trace_section(fd, &table, "__debug_line_str", budget);
            }
            aic_rt_sys_free(table.at);
        }
        aic_rt_sys_free(first.at);
    }
    close(fd);
    return is_same;
}
#else
typedef struct {
    void* const* returns;
    AicRtTraceFrame* frames;
    int count;
} AicRtTraceProgram;

/* The first object is the program itself. */
static int aic_rt_trace_on_object(struct dl_phdr_info* info, size_t size, void* raw) {
    AicRtTraceProgram* program = (AicRtTraceProgram*)raw;
    (void)size;
    for (int i = 0; i < program->count; ++i) {
        uint64_t address =
            (uint64_t)(uintptr_t)program->returns[i] - 1 - (uint64_t)info->dlpi_addr;
        for (int j = 0; j < info->dlpi_phnum; ++j) {
            const ElfW(Phdr)* segment = &info->dlpi_phdr[j];
            if (segment->p_type == PT_LOAD && address >= segment->p_vaddr &&
                address - segment->p_vaddr < segment->p_memsz) {
                program->frames[i].address = address;
            }
        }
    }
    return 1;
}

static int aic_rt_trace_load(
    void* const* returns, AicRtTraceFrame* frames, int count, AicRtTraceParts* parts
) {
    AicRtTraceProgram program = {returns, frames, count};
    (void)dl_iterate_phdr(aic_rt_trace_on_object, &program);
    int fd = open("/proc/self/exe", O_RDONLY | O_CLOEXEC);
    if (fd < 0) {
        return 0;
    }
    AicRtTracePart none = {NULL, 0};
    AicRtTracePart table = none;
    AicRtTracePart names = none;
    Elf64_Ehdr header;
    memset(&header, 0, sizeof(header));
    AicRtTracePart first = aic_rt_trace_read(fd, 0, sizeof(header), &parts->budget);
    size_t count_of_sections = 0;
    if (first.at != NULL) {
        memcpy(&header, first.at, sizeof(header));
        size_t size = (size_t)header.e_shnum * sizeof(Elf64_Shdr);
        if (memcmp(header.e_ident, ELFMAG, SELFMAG) == 0 &&
            header.e_ident[EI_CLASS] == ELFCLASS64 &&
            header.e_shentsize == sizeof(Elf64_Shdr) && size <= AIC_RT_TRACE_MAX_TABLE) {
            table = aic_rt_trace_read(fd, header.e_shoff, size, &parts->budget);
            count_of_sections = table.size / sizeof(Elf64_Shdr);
        }
        aic_rt_sys_free(first.at);
    }
    if (count_of_sections > header.e_shstrndx) {
        Elf64_Shdr section;
        memcpy(&section, table.at + header.e_shstrndx * sizeof(section), sizeof(section));
        if (section.sh_size <= AIC_RT_TRACE_MAX_TABLE) {
            names = aic_rt_trace_read(fd, section.sh_offset, section.sh_size, &parts->budget);
        }
    }
    for (size_t i = 0; i < count_of_sections; ++i) {
        Elf64_Shdr section;
        memcpy(&section, table.at + i * sizeof(section), sizeof(section));
        const char* name = aic_rt_trace_text_at(&names, section.sh_name);
        if (name == NULL || section.sh_type == SHT_NOBITS ||
            (section.sh_flags & SHF_COMPRESSED) != 0) {
            continue;
        }
        AicRtTracePart* part = strcmp(name, ".debug_line") == 0 ? &parts->lines
            : strcmp(name, ".debug_line_str") == 0              ? &parts->line_strings
            : strcmp(name, ".symtab") == 0                      ? &parts->symbols
            : strcmp(name, ".strtab") == 0                      ? &parts->symbol_names
                                                                : NULL;
        if (part != NULL && part->at == NULL) {
            *part = aic_rt_trace_read(fd, section.sh_offset, section.sh_size, &parts->budget);
        }
    }
    aic_rt_sys_free(table.at);
    aic_rt_sys_free(names.at);
    close(fd);
    return 1;
}

/* On Linux the system gives no names for the functions of a program. */
static void aic_rt_trace_find_names(
    const AicRtTraceParts* parts, AicRtTraceFrame* frames, int count
) {
    for (size_t at = 0; at + sizeof(Elf64_Sym) <= parts->symbols.size; at += sizeof(Elf64_Sym)) {
        Elf64_Sym symbol;
        memcpy(&symbol, parts->symbols.at + at, sizeof(symbol));
        if (ELF64_ST_TYPE(symbol.st_info) != STT_FUNC || symbol.st_shndx == SHN_UNDEF) {
            continue;
        }
        for (int i = 0; i < count; ++i) {
            AicRtTraceFrame* frame = &frames[i];
            if (frame->address < symbol.st_value ||
                frame->address - symbol.st_value >= symbol.st_size) {
                continue;
            }
            const char* name = aic_rt_trace_text_at(&parts->symbol_names, symbol.st_name);
            if (name != NULL) {
                uint64_t offset = frame->address + 1 - symbol.st_value;
                (void)snprintf(
                    frame->name, sizeof(frame->name), " %s + %" PRIu64, name, offset
                );
            }
        }
    }
}
#endif

/* What the debug information says about each frame, for `aic_rt_sys_free`, or NULL. */
static AicRtTraceFrame* aic_rt_trace_of(void* const* returns, int count) {
    if (count <= 0 || count > AIC_RT_TRACE_FRAMES) {
        return NULL;
    }
    int saved_errno = errno;
    size_t size = (size_t)count * sizeof(AicRtTraceFrame);
    AicRtTraceFrame* frames = (AicRtTraceFrame*)aic_rt_sys_try_malloc(size);
    if (frames != NULL) {
        memset(frames, 0, size);
        AicRtTraceParts parts;
        memset(&parts, 0, sizeof(parts));
        parts.budget = AIC_RT_TRACE_MAX_BYTES;
        if (aic_rt_trace_load(returns, frames, count, &parts)) {
            if (parts.lines.at != NULL) {
                aic_rt_trace_find_lines(&parts, frames, count);
            }
#ifdef __linux__
            aic_rt_trace_find_names(&parts, frames, count);
#endif
        }
        aic_rt_sys_free(parts.lines.at);
        aic_rt_sys_free(parts.line_strings.at);
        aic_rt_sys_free(parts.symbols.at);
        aic_rt_sys_free(parts.symbol_names.at);
    }
    errno = saved_errno;
    return frames;
}
#endif
