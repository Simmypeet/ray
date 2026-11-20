///
/// Checks the example programs and prints what the checker makes of each.
///
def main(): Unit \ IO =
    foreach ((title, decls) <- Examples.all()) {
        println("== ${title}");
        println(Checked.fmt(Check.program(decls)));
        println("")
    }
