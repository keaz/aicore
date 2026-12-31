"""Shows the values of a Liyana program in lldb and gdb in the way the source has them.

`liyana build --debug-info` puts this file into the debug information. A type is known by
its name and its members: a `String` and a `Vec` have `ptr`, `len` and `cap`, and an enum
has the enumeration `variant`.

An enum of an address and of nothing has no number for the variant. Then `variant` has the
size of an address and a name only for the variant without a payload, where it is zero.
"""

# A `len` that is wrong must not make a debugger read all of the memory.
MAX_BYTES = 4096
MAX_ITEMS = 1000
SIZE_OF_ADDRESS = 8


def kind_of(name, names, first_is_enumeration):
    """What the type `name` with these members is. A struct can have the same members."""
    if names == ["ptr", "len", "cap"]:
        base = (name or "").split("[")[0]
        return base if base in ("String", "Vec") else None
    return "enum" if names[:1] == ["variant"] and first_is_enumeration else None


try:
    import lldb
except ImportError:
    lldb = None

if lldb is not None:

    def _kind(sbtype):
        if sbtype.GetTypeClass() != lldb.eTypeClassStruct or not sbtype.GetNumberOfFields():
            return None
        fields = [sbtype.GetFieldAtIndex(i) for i in range(min(sbtype.GetNumberOfFields(), 4))]
        first = fields[0].GetType().GetTypeClass()
        names = [field.GetName() for field in fields]
        return kind_of(sbtype.GetName(), names, first == lldb.eTypeClassEnumeration)

    def is_string(sbtype, _):
        return _kind(sbtype) == "String"

    def is_vec(sbtype, _):
        return _kind(sbtype) == "Vec"

    def is_enum(sbtype, _):
        return _kind(sbtype) == "enum"

    def _member(value, name):
        return value.GetNonSyntheticValue().GetChildMemberWithName(name)

    def string_summary(value, _):
        size = _member(value, "len").GetValueAsSigned(-1)
        address = _member(value, "ptr").GetValueAsUnsigned(0)
        if size == 0:
            return '""'
        if size < 0 or address == 0:
            return None
        error = lldb.SBError()
        data = value.GetProcess().ReadMemory(address, min(size, MAX_BYTES), error)
        if not error.Success():
            return None
        text = data.decode("utf-8", "replace").replace("\\", "\\\\").replace('"', '\\"')
        text = text.replace("\n", "\\n").replace("\r", "\\r").replace("\t", "\\t")
        return '"%s"%s' % (text, "" if size <= MAX_BYTES else "... (%d bytes)" % size)

    def vec_summary(value, _):
        return "len = %d" % _member(value, "len").GetValueAsSigned(-1)

    def _variant(value):
        variant = _member(value, "variant")
        if variant.GetByteSize() == SIZE_OF_ADDRESS and variant.GetValueAsUnsigned(0) != 0:
            return value.GetType().GetCanonicalType().GetFieldAtIndex(1).GetName()
        return variant.GetValue()

    def enum_summary(value, _):
        return _variant(value)

    class VecItems:
        def __init__(self, value, _):
            self.value = value

        def update(self):
            self.ptr = _member(self.value, "ptr")
            self.item = self.ptr.GetType().GetPointeeType()
            size = _member(self.value, "len").GetValueAsSigned(0)
            is_there = self.ptr.GetValueAsUnsigned(0) != 0
            self.count = max(0, min(size, MAX_ITEMS)) if is_there else 0

        def num_children(self):
            return self.count

        def get_child_index(self, name):
            digits = name.strip("[]")
            return int(digits) if digits.isdigit() else -1

        def get_child_at_index(self, index):
            if not 0 <= index < self.count:
                return None
            offset = index * self.item.GetByteSize()
            return self.ptr.CreateChildAtOffset("[%d]" % index, offset, self.item)

    class EnumValue:
        def __init__(self, value, _):
            self.value = value

        def update(self):
            name = _variant(self.value)
            self.child = _member(self.value, name) if name else None

        def num_children(self):
            return int(self.child is not None and self.child.IsValid())

        def get_child_index(self, name):
            return 0 if self.num_children() and name == self.child.GetName() else -1

        def get_child_at_index(self, index):
            return self.child if index == 0 and self.num_children() else None

    def __lldb_init_module(debugger, _):
        here = __name__
        commands = [
            "summary add -F {0}.string_summary --recognizer-function {0}.is_string",
            "summary add -e -F {0}.vec_summary --recognizer-function {0}.is_vec",
            "summary add -e -F {0}.enum_summary --recognizer-function {0}.is_enum",
            "synthetic add -l {0}.VecItems --recognizer-function {0}.is_vec",
            "synthetic add -l {0}.EnumValue --recognizer-function {0}.is_enum",
        ]
        # An older lldb knows no recognizers. It shows the members then.
        result = lldb.SBCommandReturnObject()
        for command in commands:
            command = "type " + command.format(here)
            debugger.GetCommandInterpreter().HandleCommand(command, result)


try:
    import gdb
except ImportError:
    gdb = None

if gdb is not None:

    class StringPrinter:
        def __init__(self, value):
            self.value = value

        def to_string(self):
            size = int(self.value["len"])
            if size == 0:
                return ""
            if size < 0 or int(self.value["ptr"]) == 0:
                return None
            return self.value["ptr"].lazy_string("utf-8", length=size)

        def display_hint(self):
            return "string"

    class VecPrinter:
        def __init__(self, value):
            self.value = value

        def to_string(self):
            return "len = %d" % int(self.value["len"])

        def children(self):
            size = int(self.value["len"]) if int(self.value["ptr"]) != 0 else 0
            for index in range(max(0, min(size, MAX_ITEMS))):
                yield "[%d]" % index, self.value["ptr"][index]

        def display_hint(self):
            return "array"

    class EnumPrinter:
        def __init__(self, value):
            self.value = value
            variant = value["variant"]
            self.variant = str(variant)
            if variant.type.sizeof == SIZE_OF_ADDRESS and int(variant) != 0:
                self.variant = value.type.strip_typedefs().fields()[1].name

        def to_string(self):
            return self.variant

        def children(self):
            if any(field.name == self.variant for field in self.value.type.fields()):
                yield self.variant, self.value[self.variant]

    PRINTERS = {"String": StringPrinter, "Vec": VecPrinter, "enum": EnumPrinter}

    def find_printer(value):
        kind = value.type.strip_typedefs()
        if kind.code != gdb.TYPE_CODE_STRUCT or not kind.fields():
            return None
        fields = kind.fields()[:4]
        is_enumeration = fields[0].type.strip_typedefs().code == gdb.TYPE_CODE_ENUM
        names = [field.name for field in fields]
        printer = PRINTERS.get(kind_of(kind.name, names, is_enumeration))
        return printer(value) if printer else None

    (gdb.current_objfile() or gdb).pretty_printers.append(find_printer)
