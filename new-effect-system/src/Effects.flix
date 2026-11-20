///
/// The supply of inference variables.
///
pub eff Fresh {
    def fresh(k: Kind): Type
}

///
/// The constraints a judgment produces: the `⇝ C` of `Γ ⊢ ε₁ ≤ ε₂ ⇝ C`.
///
/// Inference emits what the solver has to prove. A relation emits the outlives constraints it
/// needs, and whatever it has to leave to the solver.
///
pub eff Emit {
    def emit(c: Constraint): Unit
}

pub eff Report {
    def report(e: TypeError): Unit
}

///
/// The state of the solver.
///
pub eff Store {
    // The type an inference variable is bound to. A row variable is bound when it is closed.
    def probe(v: IVar): Option[Type]
    def bind(v: IVar, t: Type): Unit
    // low(ρ): the guarded entries that have flowed into ρ. It only grows.
    def low(v: IVar): List[Guarded]
    def grow(v: IVar, g: Guarded): Unit
    // Records `longer: shorter`.
    def outlives(longer: Type, shorter: Type): Unit
    // Whether the store has changed since this was last asked.
    def changed(): Bool
}

///
/// Handlers.
///
mod Run {

    pub def fresh(f: Unit -> a \ ef): a \ (ef - Fresh) = freshFrom(0, f)

    ///
    /// Runs `f` with inference variables numbered from `start`.
    ///
    pub def freshFrom(start: Int32, f: Unit -> a \ ef): a \ (ef - Fresh) = region rc {
        let next = Ref.fresh(rc, start);
        run { f() } with handler Fresh {
            def fresh(k, resume) = {
                let n = Ref.get(next);
                Ref.put(n + 1, next);
                resume(Type.Infer(IVar.IVar(n, k)))
            }
        }
    }

    ///
    /// Runs `f` and returns what it emitted, in order.
    ///
    pub def emits(f: Unit -> a \ ef): (a, List[Constraint]) \ (ef - Emit) = region rc {
        let buf = MutList.empty(rc);
        let r = run { f() } with handler Emit {
            def emit(c, resume) = { MutList.push(c, buf); resume() }
        };
        (r, MutList.toList(buf))
    }

    ///
    /// Runs `f` and drops what it emitted.
    ///
    pub def quiet(f: Unit -> a \ ef): a \ (ef - Emit) =
        run { f() } with handler Emit {
            def emit(_, resume) = resume()
        }

    ///
    /// Runs `f` and returns the errors it reported, each one once.
    ///
    pub def reports(f: Unit -> a \ ef): (a, List[TypeError]) \ (ef - Report) = region rc {
        let buf = MutList.empty(rc);
        let r = run { f() } with handler Report {
            def report(e, resume) = {
                if (MutList.memberOf(e, buf)) () else MutList.push(e, buf);
                resume()
            }
        };
        (r, MutList.toList(buf))
    }

    ///
    /// Runs `f` with an empty store and returns the outlives constraints it recorded.
    ///
    pub def store(f: Unit -> a \ ef): (a, List[(Type, Type)]) \ (ef - Store) = region rc {
        let bindings = MutMap.empty(rc);
        let lows = MutMap.empty(rc);
        let regions = MutList.empty(rc);
        let dirty = Ref.fresh(rc, false);
        let r = run { f() } with handler Store {
            def probe(v, resume) = resume(MutMap.get(v, bindings))
            def bind(v, t, resume) = {
                MutMap.put(v, t, bindings);
                Ref.put(true, dirty);
                resume()
            }
            def low(v, resume) = resume(MutMap.getWithDefault(v, Nil, lows))
            def grow(v, g, resume) = {
                MutMap.put(v, MutMap.getWithDefault(v, Nil, lows) ::: (g :: Nil), lows);
                Ref.put(true, dirty);
                resume()
            }
            def outlives(longer, shorter, resume) = {
                if (longer == shorter or MutList.memberOf((longer, shorter), regions)) ()
                else {
                    MutList.push((longer, shorter), regions);
                    Ref.put(true, dirty)
                };
                resume()
            }
            def changed(resume) = {
                let d = Ref.get(dirty);
                Ref.put(false, dirty);
                resume(d)
            }
        };
        (r, MutList.toList(regions))
    }

}
