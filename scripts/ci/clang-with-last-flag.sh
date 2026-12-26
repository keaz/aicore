#!/bin/sh
# Stands in for clang (`AIC_CLANG`) and adds one more flag after all others.
#
#   AIC_REAL_CLANG       the compiler to use, `clang` by default
#   AIC_CLANG_LAST_FLAG  the flag, for example `-O1`
exec "${AIC_REAL_CLANG:-clang}" "$@" "$AIC_CLANG_LAST_FLAG"
