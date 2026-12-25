#!/bin/bash
# Stands in for clang while a gate builds many programs (`AIC_CLANG`). The C
# runtime is the same file in all of them, so it is compiled once for each set of
# flags, and every program links that object. Clang would compile the runtime
# apart from the program anyway.
#
#   AIC_RUNTIME_CACHE   directory for the objects; the gate removes it
#   AIC_REAL_CLANG      the compiler to use, `clang` by default
#   AIC_CLANG_LAST_FLAG one more flag after all others, for example `-O1`
set -u

clang="${AIC_REAL_CLANG:-clang}"
set -- "$@" ${AIC_CLANG_LAST_FLAG:+"$AIC_CLANG_LAST_FLAG"}
runtime=""
flags=() # for the object, without what differs from program to program
paths=()
is_output=0
for argument in "$@"; do
  if [ "$is_output" = 1 ]; then
    is_output=0
    continue
  fi
  case "$argument" in
    -c) exec "$clang" "$@" ;;
    -o) is_output=1 ;;
    */runtime.c) runtime="$argument" ;;
    -f*-prefix-map=*) paths+=("$argument") ;;
    -l* | -L* | -Wl,* | *.ll | *.c | *.o | *.a) ;;
    *) flags+=("$argument") ;;
  esac
done
if [ -z "$runtime" ]; then
  exec "$clang" "$@"
fi

object="$AIC_RUNTIME_CACHE/$(printf '%s\n' "${flags[@]}" | cksum | tr -d ' ').o"
if [ ! -f "$object" ]; then
  # Several programs can start at the same time: the last one to finish wins.
  "$clang" "${paths[@]}" "${flags[@]}" -c "$runtime" -o "$object.$$" || exit 1
  mv "$object.$$" "$object"
fi

arguments=()
for argument in "$@"; do
  if [ "$argument" = "$runtime" ]; then
    argument="$object"
  fi
  arguments+=("$argument")
done
exec "$clang" "${arguments[@]}"
