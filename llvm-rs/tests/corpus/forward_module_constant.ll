@buf = global [8 x i8] zeroinitializer
@offset = global i64 ptrtoint (ptr getelementptr ([8 x i8], ptr @buf, i64 0, i64 1) to i64)
