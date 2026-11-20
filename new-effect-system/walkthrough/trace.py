#!/usr/bin/env python3
"""Runs the solver with logging, for the section "Traces" of the walkthrough.

It copies the prototype to build/trace, adds printing to that copy (the prototype
itself is not touched), runs it on a few programs and writes what it printed to
trace.log. gen.py cuts the excerpts the paper shows out of that file.
"""
import os
import re
import shutil
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.join(HERE, "..")
WORK = os.path.join(HERE, "build", "trace")


def patch(path, replacements):
    with open(path, encoding="utf8") as f:
        text = f.read()
    for old, new in replacements:
        if old not in text:
            sys.exit(f"{os.path.basename(path)} has changed: cannot find\n{old}")
        text = text.replace(old, new, 1)
    with open(path, "w", encoding="utf8") as f:
        f.write(text)


SOLVE = [
    # one round of the main loop
    (
        """        let inert = propagate(env, wanted);
        let kept = List.map(fst, inert);
        match closeRows(env, inert) {
            case Some(formed) => saturate(env, formed ::: kept)
            case None => match defaulted(env, inert) {
                case Nil => inert
                case cs  => saturate(env, cs ::: kept)
            }
        }
""",
        """        trace("propagate");
        let inert = propagate(env, wanted);
        let kept = List.map(fst, inert);
        traceInert(env, inert);
        match closeRows(env, inert) {
            case Some(formed) => {
                foreach (c <- formed) trace("  the closed row needs  ${Constraint.fmt(c)}");
                saturate(env, formed ::: kept)
            }
            case None => match defaulted(env, inert) {
                case Nil => { trace("stop"); inert }
                case cs  => {
                    foreach (c <- cs) trace("default: adds  ${Constraint.fmt(c)}");
                    saturate(env, cs ::: kept)
                }
            }
        }

    pub def trace(s: String): Unit \\ Store = unchecked_cast(println(s) as _ \\ Store)

    pub def describe(c: Constraint): String \\ Store = Constraint.fmt(Constraint.mapLeaves(Unify.zonkLeaf, c))

    pub def traceStep(before: String, status: Status, emitted: List[Constraint]): Unit \\ Store = {
        trace("  step  ${before}   =>  ${fmtStatus(status)}");
        foreach (e <- emitted) trace("          emits  ${Constraint.fmt(e)}")
    }

    pub def traceInert(env: ConstrEnv, inert: List[(Constraint, Status)]): Unit \\ Store = {
        trace("  what is left:");
        if (List.isEmpty(inert)) trace("    nothing") else ();
        foreach ((c, st) <- inert) trace("    ${fmtStatus(st)}  ${Constraint.fmt(c)}");
        dumpLows(env, inert)
    }

    pub def fmtStatus(st: Status): String = match st {
        case Status.Done          => "Done"
        case Status.Hold          => "Hold"
        case Status.Wait(_, Nil)  => "Wait"
        case Status.Wait(_, chs)  => "Wait (${List.joinWith(fmtChoice, "; ", chs)})"
    }

    pub def fmtChoice(ch: Choice): String = match ch {
        case Choice.Choice(_, l, cands, d) =>
            "${Label.fmt(l)} is one of ${List.joinWith(Label.fmt, ", ", cands)}${if (d) ", by default the first" else ""}"
    }

    pub def dumpLows(env: ConstrEnv, inert: List[(Constraint, Status)]): Unit \\ Store =
        let cs = List.map(match (c, _) -> Constraint.mapLeaves(Unify.zonkLeaf, c), inert);
        let universe = List.distinct(List.flatMap(c -> List.flatMap(rowVars, Constraint.types(c)), cs));
        foreach (v <- universe) trace("    low(${Type.fmt(Type.Infer(v))}) = ${Type.fmt(Row.mk(Flow.lowOf(env, v)))}")
""",
    ),
    # one step
    (
        """                let (status, emitted) = Run.emits(() -> step(env, c));
""",
        """                let before = describe(c);
                let (status, emitted) = Run.emits(() -> step(env, c));
                traceStep(before, status, emitted);
""",
    ),
    # closing
    (
        """            let gs = Flow.lowOf(env, v);
            Store.bind(v, Row.mk(gs));
""",
        """            let gs = Flow.lowOf(env, v);
            trace("close  ${Type.fmt(Type.Infer(v))} := ${Type.fmt(Row.mk(gs))}");
            Store.bind(v, Row.mk(gs));
""",
    ),
    # the outlives constraints, at the end
    (
        """            leftovers(inert);
            probesOf(env, inert)
        }));
""",
        """            leftovers(inert);
            probesOf(env, inert)
        }));
        foreach ((a, b) <- outlives) println("outlives  ${Type.fmt(a)}: ${Type.fmt(b)}");
        foreach (e <- errors) println("error  ${TypeError.fmt(e)}");
""",
    ),
    (
        "    pub def solution(env: ConstrEnv, wanted: List[Constraint]): Solution \\ Fresh =",
        "    pub def solution(env: ConstrEnv, wanted: List[Constraint]): Solution \\ {Fresh, IO} =",
    ),
]

CHECK = [
    ("pub def program(decls: List[Decl]): Checked = Run.fresh(() -> {",
     "pub def program(decls: List[Decl]): Checked \\ IO = Run.fresh(() -> {"),
    ("pub def bodies(env: ConstrEnv, d: Decl): Map[String, (Type, Type)] \\ {Fresh, Report} = match d {\n        case Decl.Def(s, e) => match Map.get(s#name, env#fns) {\n            case Some(Scheme.Forall(vars, preds, Type.Fn(ps, r, row))) =>\n",
     "pub def bodies(env: ConstrEnv, d: Decl): Map[String, (Type, Type)] \\ {Fresh, Report, IO} = match d {\n        case Decl.Def(s, e) => match Map.get(s#name, env#fns) {\n            case Some(Scheme.Forall(vars, preds, Type.Fn(ps, r, row))) =>\n                println(\"#### ${s#name}\");\n                println(\"givens  ${List.joinWith(Pred.fmt, \", \", preds)}\");\n"),
    ("pub def method(env: ConstrEnv, inst: InstDecl, m: String, e: Expr): Map[String, (Type, Type)] \\ {Fresh, Report} =",
     "pub def method(env: ConstrEnv, inst: InstDecl, m: String, e: Expr): Map[String, (Type, Type)] \\ {Fresh, Report, IO} =\n        println(\"#### ${inst#name}.${m}\");"),
    ("pub def body(env: ConstrEnv, scope: Scope, locals: Locals, e: Expr, ret: Type, row: Type): Map[String, (Type, Type)] \\ {Fresh, Report} =\n        let (_, wanted) = Run.emits(() -> {",
     "pub def body(env: ConstrEnv, scope: Scope, locals: Locals, e: Expr, ret: Type, row: Type): Map[String, (Type, Type)] \\ {Fresh, Report, IO} =\n        let (_, wanted) = Run.emits(() -> {"),
    ("        let sol = Solve.solution(env, wanted);",
     "        println(\"generated:\");\n        foreach (c <- wanted) println(\"  ${Constraint.fmt(c)}\");\n        let sol = Solve.solution(env, wanted);"),
]

# A region is printed with its number, so that two of them can be told apart.
TYPE = [
    ('        case Type.Infer(IVar.IVar(_, Kind.Lifetime)) => "\'_"',
     '        case Type.Infer(IVar.IVar(n, Kind.Lifetime)) => "\'r${n}"'),
]

MAIN = '''
def main(): Unit \\ IO =
    foreach ((title, decls) <- Traced.programs()) {
        println("######## ${title}");
        let c = Check.program(decls);
        println("######## end");
        println(Checked.fmt(c))
    }

mod Traced {

    use Dsl.{n, minus}

    pub def programs(): List[(String, List[Decl])] = List#{
        ("transform", Examples.transform() ::: List#{
            Examples.handleTransformWith(n("e"), minus(n("e"), n("Transform"))), Examples.useTransform()}),
        ("collect", Examples.collectRefsUnsafe()),
        ("nearest", Examples.nearestHandler()),
        ("split", Examples.twoRests(Nil)),
        ("readers", Examples.challenge()),
        ("logs", Examples.logReaders(Bound.Outlives("p", "r") :: Bound.Outlives("q", "r") :: Nil))
    }

}
'''


def main():
    shutil.rmtree(WORK, ignore_errors=True)
    os.makedirs(WORK)
    shutil.copy(os.path.join(ROOT, "flix.toml"), WORK)
    shutil.copytree(os.path.join(ROOT, "src"), os.path.join(WORK, "src"))
    patch(os.path.join(WORK, "src", "Solve.flix"), SOLVE)
    patch(os.path.join(WORK, "src", "Check.flix"), CHECK)
    patch(os.path.join(WORK, "src", "Type.flix"), TYPE)
    with open(os.path.join(WORK, "src", "Main.flix"), "w", encoding="utf8") as f:
        f.write(MAIN)
    out = subprocess.run(["flix", "run"], cwd=WORK, capture_output=True, text=True, timeout=600)
    text = re.sub(r"\x1b\[[0-9;]*m", "", out.stdout)
    start = text.find("########")
    if start < 0:
        sys.exit("the traced run failed:\n" + text[-3000:] + out.stderr[-2000:])
    with open(os.path.join(HERE, "trace.log"), "w", encoding="utf8") as f:
        f.write(text[start:])
    print(f"trace.log written, {text[start:].count(chr(10))} lines")


if __name__ == "__main__":
    main()
