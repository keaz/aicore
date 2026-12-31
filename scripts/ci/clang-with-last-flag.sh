#!/bin/sh
# Stands in for clang (`LIYANA_CLANG`) and adds one more flag after all others.
#
#   LIYANA_REAL_CLANG       the compiler to use, `clang` by default
#   LIYANA_CLANG_LAST_FLAG  the flag, for example `-O1`
exec "${LIYANA_REAL_CLANG:-clang}" "$@" "$LIYANA_CLANG_LAST_FLAG"
