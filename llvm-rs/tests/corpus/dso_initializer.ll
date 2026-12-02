source_filename = "dso_initializer.c"

@d = global ptr dso_local_equivalent @f
@n = global ptr no_cfi @f

define void @f() {
  ret void
}
