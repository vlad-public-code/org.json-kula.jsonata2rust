//! `$map` / `$filter` / `$reduce` with a lambda literal whose body is in the kernel subset
//! (`function($i){ $i.price * $i.qty }`, `function($a, $b){ $a + $b }`, ...).
//!
//! The kernel loops over the array natively, stores the callback's parameters in the first slots of
//! the variable array (outer variables the body reads follow them), evaluates the body and builds
//! the result. It deopts (the builtin then runs with the real closure) on anything but the plain
//! cases: a non-array input, a body result that is not a number / boolean / undefined (map), an
//! error condition, ...

use cranelift_codegen::ir::condcodes::IntCC;
use cranelift_codegen::ir::{types, InstBuilder};

use super::expr::{with_emitter, Elem, VarList, E};
use super::layout::*;
use super::{Entry, Jit};
use crate::runtime::value::Value;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum HofKind {
    Map,
    Filter,
    Reduce,
}

/// `(array, variables, out, out_count) -> status`
pub type HofFn = unsafe extern "C" fn(*const Value<'static>, *mut Value<'static>, *mut Value<'static>, *mut u64) -> u32;

pub struct HofKernel {
    /// Late-bound: set when the expression's code is finalized ([`Jit::finish`]).
    f: Entry,
    pub kind: HofKind,
    pub nparams: usize,
    /// outer variables of the body as (hops, slot) seen from the *call site*, stored after the parameters
    pub outer: VarList,
    _body: E,
}

impl HofKernel {
    pub fn build(jit: &Jit, kind: HofKind, nparams: usize, body: E, outer: VarList) -> Option<HofKernel> {
        let desc = body.describe();
        let p = with_emitter(jit, "hof", 4, |em, params, _| {
            let (arr, outp, nout) = (params[0], params[2], params[3]);
            let mf = em.mf;
            let vars = em.vars;
            let (cur, end, idx, wp, count) = (
                em.b.declare_var(types::I64),
                em.b.declare_var(types::I64),
                em.b.declare_var(types::I64),
                em.b.declare_var(types::I64),
                em.b.declare_var(types::I64),
            );
            let (acc0, acc1) = (em.b.declare_var(types::I64), em.b.declare_var(types::I64));
            let (lp, body_blk, done) = (em.b.create_block(), em.b.create_block(), em.b.create_block());

            // the input must be a native array
            let t = em.b.ins().load(types::I8, mf, arr, 0);
            let is_arr = em.b.ins().icmp_imm_s(IntCC::Equal, t, TAG_ARRAY);
            let go = em.b.create_block();
            em.b.ins().brif(is_arr, go, &[], em.deopt, &[]);
            em.b.switch_to_block(go);
            let a = em.b.ins().load(types::I64, mf, arr, PAYLOAD);
            let ip = em.b.ins().load(types::I64, mf, a, ARRAY_ITEMS_PTR);
            let len = em.b.ins().load(types::I64, mf, a, ARRAY_ITEMS_LEN);
            let bytes = em.b.ins().ishl_imm_u(len, 4);
            let e = em.b.ins().iadd(ip, bytes);
            em.b.def_var(end, e);
            let zero = em.b.ins().iconst(types::I64, 0);
            em.b.def_var(idx, zero);
            em.b.def_var(count, zero);
            em.b.def_var(wp, outp);

            if kind == HofKind::Reduce {
                // start from the initial value; without one, from the first item
                let it = em.b.ins().load(types::I8, mf, outp, 0);
                let no_init = em.b.ins().icmp_imm_s(IntCC::Equal, it, TAG_UNDEFINED);
                let has_items = em.b.ins().icmp_imm_s(IntCC::NotEqual, len, 0);
                let from_first = em.b.ins().band(no_init, has_items);
                let (first, init) = (em.b.create_block(), em.b.create_block());
                em.b.ins().brif(from_first, first, &[], init, &[]);
                em.b.switch_to_block(first);
                let w0 = em.b.ins().load(types::I64, mf, ip, 0);
                let w1 = em.b.ins().load(types::I64, mf, ip, 8);
                em.b.def_var(acc0, w0);
                em.b.def_var(acc1, w1);
                let c = em.b.ins().iadd_imm_s(ip, VALUE_SIZE as i64);
                em.b.def_var(cur, c);
                em.b.ins().jump(lp, &[]);
                em.b.switch_to_block(init);
                let w0 = em.b.ins().load(types::I64, mf, outp, 0);
                let w1 = em.b.ins().load(types::I64, mf, outp, 8);
                em.b.def_var(acc0, w0);
                em.b.def_var(acc1, w1);
                em.b.def_var(cur, ip);
                em.b.ins().jump(lp, &[]);
            } else {
                em.b.def_var(cur, ip);
                em.b.ins().jump(lp, &[]);
            }

            em.b.switch_to_block(lp);
            let c = em.b.use_var(cur);
            let en = em.b.use_var(end);
            let fin = em.b.ins().icmp(IntCC::UnsignedGreaterThanOrEqual, c, en);
            em.b.ins().brif(fin, done, &[], body_blk, &[]);

            em.b.switch_to_block(body_blk);
            let addr = em.b.use_var(cur);
            let next = em.b.ins().iadd_imm_s(addr, VALUE_SIZE as i64);
            em.b.def_var(cur, next);
            let w0 = em.b.ins().load(types::I64, mf, addr, 0);
            let w1 = em.b.ins().load(types::I64, mf, addr, 8);
            let i = em.b.use_var(idx);
            if kind == HofKind::Reduce {
                // ($acc, $item)
                let (a0, a1) = (em.b.use_var(acc0), em.b.use_var(acc1));
                em.b.ins().store(mf, a0, vars, 0);
                em.b.ins().store(mf, a1, vars, 8);
                em.b.ins().store(mf, w0, vars, VALUE_SIZE);
                em.b.ins().store(mf, w1, vars, VALUE_SIZE + 8);
            } else {
                em.b.ins().store(mf, w0, vars, 0);
                em.b.ins().store(mf, w1, vars, 8);
                if nparams >= 2 {
                    // ($item, $index)
                    let tn = em.b.ins().iconst(types::I64, TAG_NUMBER);
                    let fi = em.b.ins().fcvt_from_sint(types::F64, i);
                    let bits = em.b.ins().bitcast(types::I64, cranelift_codegen::ir::MemFlagsData::new(), fi);
                    em.b.ins().store(mf, tn, vars, VALUE_SIZE);
                    em.b.ins().store(mf, bits, vars, VALUE_SIZE + 8);
                }
            }
            let i2 = em.b.ins().iadd_imm_s(i, 1);
            em.b.def_var(idx, i2);

            let dummy = em.b.ins().iconst(types::I64, 0);
            let dt = em.b.ins().iconst(types::I8, TAG_UNDEFINED);
            let v = em.eval(&body, Elem { t: dt, p: dummy, obj: dummy });

            match kind {
                HofKind::Reduce => {
                    let is_n = em.b.ins().icmp_imm_s(IntCC::Equal, v.t, TAG_NUMBER);
                    let ok = em.b.create_block();
                    em.b.ins().brif(is_n, ok, &[], em.deopt, &[]);
                    em.b.switch_to_block(ok);
                    let tn = em.b.ins().iconst(types::I64, TAG_NUMBER);
                    em.b.def_var(acc0, tn);
                    em.b.def_var(acc1, v.p);
                    em.b.ins().jump(lp, &[]);
                }
                HofKind::Map => {
                    let (num, not_num, boolb, not_bool, skip) = (
                        em.b.create_block(),
                        em.b.create_block(),
                        em.b.create_block(),
                        em.b.create_block(),
                        em.b.create_block(),
                    );
                    let w = em.b.use_var(wp);
                    let is_n = em.b.ins().icmp_imm_s(IntCC::Equal, v.t, TAG_NUMBER);
                    em.b.ins().brif(is_n, num, &[], not_num, &[]);
                    em.b.switch_to_block(num);
                    let tn = em.b.ins().iconst(types::I64, TAG_NUMBER);
                    em.b.ins().store(mf, tn, w, 0);
                    em.b.ins().store(mf, v.p, w, 8);
                    let w2 = em.b.ins().iadd_imm_s(w, VALUE_SIZE as i64);
                    em.b.def_var(wp, w2);
                    let c = em.b.use_var(count);
                    let c2 = em.b.ins().iadd_imm_s(c, 1);
                    em.b.def_var(count, c2);
                    em.b.ins().jump(lp, &[]);

                    em.b.switch_to_block(not_num);
                    let is_b = em.b.ins().icmp_imm_s(IntCC::Equal, v.t, TAG_BOOL);
                    em.b.ins().brif(is_b, boolb, &[], not_bool, &[]);
                    em.b.switch_to_block(boolb);
                    let tb = em.b.ins().iconst(types::I64, TAG_BOOL);
                    em.b.ins().store(mf, tb, w, 0);
                    let b8 = em.b.ins().ireduce(types::I8, v.p);
                    em.b.ins().store(mf, b8, w, BOOL_PAYLOAD);
                    let w2 = em.b.ins().iadd_imm_s(w, VALUE_SIZE as i64);
                    em.b.def_var(wp, w2);
                    let c = em.b.use_var(count);
                    let c2 = em.b.ins().iadd_imm_s(c, 1);
                    em.b.def_var(count, c2);
                    em.b.ins().jump(lp, &[]);

                    // undefined results are dropped, anything else (strings, containers) deopts
                    em.b.switch_to_block(not_bool);
                    let is_u = em.b.ins().icmp_imm_s(IntCC::Equal, v.t, TAG_UNDEFINED);
                    em.b.ins().brif(is_u, skip, &[], em.deopt, &[]);
                    em.b.switch_to_block(skip);
                    em.b.ins().jump(lp, &[]);
                }
                HofKind::Filter => {
                    let t = em.truthy(v);
                    let (keep, skip) = (em.b.create_block(), em.b.create_block());
                    em.b.ins().brif(t, keep, &[], skip, &[]);
                    em.b.switch_to_block(keep);
                    let w = em.b.use_var(wp);
                    em.b.ins().store(mf, w0, w, 0);
                    em.b.ins().store(mf, w1, w, 8);
                    let w2 = em.b.ins().iadd_imm_s(w, VALUE_SIZE as i64);
                    em.b.def_var(wp, w2);
                    let c = em.b.use_var(count);
                    let c2 = em.b.ins().iadd_imm_s(c, 1);
                    em.b.def_var(count, c2);
                    em.b.ins().jump(lp, &[]);
                    em.b.switch_to_block(skip);
                    em.b.ins().jump(lp, &[]);
                }
            }

            em.b.switch_to_block(done);
            if kind == HofKind::Reduce {
                let (a0, a1) = (em.b.use_var(acc0), em.b.use_var(acc1));
                em.b.ins().store(mf, a0, outp, 0);
                em.b.ins().store(mf, a1, outp, 8);
            } else {
                let c = em.b.use_var(count);
                em.b.ins().store(mf, c, nout, 0);
            }
            let z = em.b.ins().iconst(types::I32, 0);
            em.b.ins().return_(&[z]);
        })?;
        jit.note(format!("{:?}(\\{nparams}) {{ {desc} }}", kind));
        Some(HofKernel { f: p, kind, nparams, outer, _body: body })
    }

    /// Run over `arr`. `vars` holds the parameters (written by the kernel) then the outer
    /// variables (filled by the caller). `out` is the output buffer (map / filter, capacity at
    /// least the array length) or, for reduce, the initial value in and the result out. Returns
    /// the number of items written (`None` = deopt).
    ///
    /// # Safety
    /// `out` must be valid for writes of `arr.array_len()` values (map / filter) or of one value
    /// holding the initial value (reduce), and must not alias `vars` or `arr`'s items.
    #[inline]
    pub unsafe fn run(&self, arr: Value<'_>, vars: &mut [Value<'_>], out: *mut Value<'_>) -> Option<u64> {
        // the kernel writes the parameters to `vars[0..2]` and reads the outer variables after them
        assert!(vars.len() >= 2 && vars.len() >= self.nparams + self.outer.len());
        // not finalized (finalization failed): deopt before anything is written
        let p = self.f.get()?;
        // SAFETY: generated with exactly this signature and finalized.
        let f = unsafe { std::mem::transmute::<*const u8, HofFn>(p) };
        let mut n = 0u64;
        // SAFETY: the kernel reads `arr`, writes `vars` and at most `len(arr)` values to `out`.
        let st = unsafe {
            f(
                &arr as *const Value<'_> as *const Value<'static>,
                vars.as_mut_ptr() as *mut Value<'static>,
                out as *mut Value<'static>,
                &mut n,
            )
        };
        if st == 0 {
            Some(n)
        } else {
            None
        }
    }
}
