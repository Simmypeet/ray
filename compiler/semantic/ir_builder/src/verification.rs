use std::fmt;

use rayc_ir::ir_function::{IRFunctionID, IRFunctionMap};
use rayc_symbol::GlobalSymbolID;

mod definition;
mod divergence;
mod scope;

#[cfg(test)]
mod test_util;

/// The function being verified, which names it in a failure.
struct Site {
    def_id: GlobalSymbolID,
    function_id: IRFunctionID,
}

impl Site {
    fn fail(&self, message: fmt::Arguments<'_>) -> ! {
        panic!(
            "IR verification failed for {:?}, function {:?}: {message}",
            self.def_id, self.function_id
        )
    }
}

pub async fn verify(functions: &IRFunctionMap) {
    for (function_id, function) in functions.functions() {
        let site = Site { def_id: functions.def_id(), function_id };
        scope::verify(&site, function).await;
        definition::verify(&site, function).await;
        divergence::verify(&site, function);
    }
}
