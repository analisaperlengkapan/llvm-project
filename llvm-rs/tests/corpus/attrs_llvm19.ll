declare void @writeback(ptr dead_on_unwind writable sret(i32) align 4)
declare void @bounded(i32 range(i32 0, 10))
declare void @initialized(ptr initializes((0, 4), (8, 12)))
declare range(i32 -5, 5) i32 @ret_bounded()
