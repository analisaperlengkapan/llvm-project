source_filename = "global_properties.c"

$g = comdat any
@g = global i32 0, section "data", partition "part", code_model "large", no_sanitize_address, no_sanitize_hwaddress, sanitize_memtag, sanitize_address_dyninit, comdat, align 16
@a = alias i32, ptr @g, partition "alias-part"
