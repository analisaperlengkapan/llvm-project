%empty = type {}

@g = global ptr getelementptr (%empty, ptr @g, i64 ptrtoint (ptr @g to i64))
