//! Aggregate over a chain of plain field names: `$sum(a.b.c)`, `$count($v.items.price)`, ...
//!
//! Native version of `walk` + `Acc` in `compile/fuse.rs`; the semantics are the same and anything
//! that function gives up on (`false`) is a deopt here.

use cranelift_codegen::ir::condcodes::{FloatCC, IntCC};
use cranelift_codegen::ir::{types, AbiParam, InstBuilder, MemFlagsData, StackSlotData, StackSlotKind, UserFuncName};
use cranelift_frontend::{FunctionBuilder, Variable};
use cranelift_module::{Linkage, Module};

use super::expr::{str_eq, Elem, Em, E};
use super::layout::*;
use super::{field_slow, Entry, FieldSlow, Jit};
use crate::runtime::shape::Symbol;
use crate::runtime::value::{flags, Value};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AggKind {
    Count,
    Sum,
    Max,
    Min,
    Avg,
}

/// Result registers of a chain kernel; the Rust side turns them into a `Value` (`Acc::finish`).
#[repr(C)]
#[derive(Default, Clone, Copy)]
pub struct AggOut {
    pub total: f64,
    pub best: f64,
    pub n: u64,
}

pub type KernelFn = unsafe extern "C" fn(*const Value<'static>, *mut AggOut) -> u32;

pub struct ChainKernel {
    /// Late-bound: set when the expression's code is finalized ([`Jit::finish`]).
    f: Entry,
    /// Owned so their addresses (embedded in the code) stay valid.
    _fields: Vec<Box<FieldSlow>>,
    /// `a.b.(expr)`: the expression evaluated for every element at the end of the field chain.
    _leaf: Option<E>,
}

impl ChainKernel {
    /// Native code for `agg` over `names` (symbol and text of every field), or `None` when the
    /// chain is not worth or not able to be compiled.
    pub fn build(jit: &Jit, agg: AggKind, names: &[(Symbol, &str)]) -> Option<ChainKernel> {
        Self::build_with(jit, agg, names, None)
    }

    /// As [`build`](Self::build), with `leaf` evaluated against every object the field chain ends
    /// at (`a.b.(c * d)`): it must read fields and capture no variables.
    pub fn build_with(jit: &Jit, agg: AggKind, names: &[(Symbol, &str)], leaf: Option<E>) -> Option<ChainKernel> {
        if names.is_empty() || names.len() > 5 {
            return None;
        }
        if let Some(l) = &leaf {
            if !l.has_field() || l.size() < 2 {
                return None;
            }
        }
        let fields: Vec<Box<FieldSlow>> = names.iter().map(|(s, n)| FieldSlow::new(*s, n)).collect();
        let f = jit.define(|module, ctx, fctx, id| {
            let mut sig = module.make_signature();
            sig.params.push(AbiParam::new(types::I64));
            sig.params.push(AbiParam::new(types::I64));
            sig.returns.push(AbiParam::new(types::I32));
            let fid = match module.declare_function(&format!("chain{id}"), Linkage::Local, &sig) {
                Ok(f) => f,
                Err(e) => {
                    super::debug(format_args!("declare_function failed: {e:?}"));
                    return None;
                }
            };
            ctx.func.signature = sig;
            ctx.func.name = UserFuncName::user(0, fid.as_u32());
            let fcfg = module.isa().frontend_config();
            {
                let mut slow_sig = module.make_signature();
                for _ in 0..3 {
                    slow_sig.params.push(AbiParam::new(types::I64));
                }
                let mut streq_sig = module.make_signature();
                streq_sig.params.push(AbiParam::new(types::I64));
                streq_sig.params.push(AbiParam::new(types::I64));
                streq_sig.returns.push(AbiParam::new(types::I64));
                let mut b = FunctionBuilder::new(&mut ctx.func, fctx);
                let slow_sig = b.import_signature(slow_sig);
                let streq_sig = b.import_signature(streq_sig);
                emit(&mut b, agg, &fields, slow_sig, streq_sig, leaf.as_ref());
                b.seal_all_blocks();
                b.finalize(fcfg);
            }
            if let Err(e) = module.define_function(fid, ctx) {
                super::debug(format_args!("define_function failed: {e:?}"));
                module.clear_context(ctx);
                return None;
            }
            super::debug(format_args!(
                "chain{id}: {} bytes of code",
                ctx.compiled_code().map_or(0, |c| c.code_info().total_size)
            ));
            module.clear_context(ctx);
            // finalized with the expression's other kernels by `Jit::finish`
            Some(fid)
        })?;
        let desc: Vec<&str> = names.iter().map(|(_, n)| *n).collect();
        match &leaf {
            Some(l) => jit.note(format!("{:?}({}.({}))", agg, desc.join("."), l.describe())),
            None => jit.note(format!("{:?}({})", agg, desc.join("."))),
        }
        Some(ChainKernel { f, _fields: fields, _leaf: leaf })
    }

    /// Run on `root` (the value the chain starts from). `None` = deopt: use the Rust code.
    #[inline]
    pub fn run(&self, root: Value<'_>) -> Option<AggOut> {
        // not finalized (finalization failed): deopt
        let p = self.f.get()?;
        // SAFETY: the function was generated with exactly this signature and finalized.
        let f = unsafe { std::mem::transmute::<*const u8, KernelFn>(p) };
        let mut out = AggOut::default();
        // SAFETY: generated code only reads `root` and its object graph and writes `out`.
        let st = unsafe { f(&root as *const Value<'_> as *const Value<'static>, &mut out) };
        if st == 0 {
            Some(out)
        } else {
            None
        }
    }
}

fn emit(
    b: &mut FunctionBuilder<'_>,
    agg: AggKind,
    fields: &[Box<FieldSlow>],
    slow_sig: cranelift_codegen::ir::SigRef,
    streq_sig: cranelift_codegen::ir::SigRef,
    leaf: Option<&E>,
) {
    let mf = MemFlagsData::trusted();
    // one cursor level per field read, plus one for the expression that runs on the final objects
    let n_levels = fields.len() + leaf.is_some() as usize;

    let entry = b.create_block();
    b.append_block_params_for_function_params(entry);
    b.switch_to_block(entry);
    let root = b.block_params(entry)[0];
    let outp = b.block_params(entry)[1];

    // state
    let total = b.declare_var(types::F64);
    let best = b.declare_var(types::F64);
    let count = b.declare_var(types::I64);
    let mut cur: Vec<Variable> = Vec::new();
    let mut end: Vec<Variable> = Vec::new();
    for _ in 0..n_levels {
        cur.push(b.declare_var(types::I64));
        end.push(b.declare_var(types::I64));
    }
    let tv = b.declare_var(types::I8);
    let pv = b.declare_var(types::I64);
    let zero_f = b.ins().f64const(0.0);
    b.def_var(total, zero_f);
    b.def_var(best, zero_f);
    let zero_i = b.ins().iconst(types::I64, 0);
    b.def_var(count, zero_i);
    let helper = b.ins().iconst(types::I64, field_slow as *const () as usize as i64);

    // blocks
    let deopt = b.create_block();
    let ok = b.create_block();
    let loops: Vec<_> = (0..n_levels).map(|_| b.create_block()).collect();
    let bodies: Vec<_> = (0..n_levels).map(|_| b.create_block()).collect();
    let slots: Vec<_> = (0..n_levels)
        .map(|_| b.create_sized_stack_slot(StackSlotData::new(StackSlotKind::ExplicitSlot, 16, 3)))
        .collect();
    let tmp_slot = b.create_sized_stack_slot(StackSlotData::new(StackSlotKind::ExplicitSlot, 16, 3));

    // root: an array is walked item by item, anything else is a one-item cursor
    let tag = b.ins().load(types::I8, mf, root, 0);
    let is_arr = b.ins().icmp_imm_s(IntCC::Equal, tag, TAG_ARRAY);
    let root_arr = b.create_block();
    let root_one = b.create_block();
    b.ins().brif(is_arr, root_arr, &[], root_one, &[]);

    b.switch_to_block(root_arr);
    let a = b.ins().load(types::I64, mf, root, PAYLOAD);
    let fl = b.ins().load(types::I8, mf, a, ARRAY_FLAGS);
    let bad = b.ins().band_imm_u(fl, (flags::TUPLE | flags::CONS) as i64);
    let root_arr2 = b.create_block();
    b.ins().brif(bad, deopt, &[], root_arr2, &[]);
    b.switch_to_block(root_arr2);
    let ip = b.ins().load(types::I64, mf, a, ARRAY_ITEMS_PTR);
    let len = b.ins().load(types::I64, mf, a, ARRAY_ITEMS_LEN);
    let bytes = b.ins().ishl_imm_u(len, 4);
    let e = b.ins().iadd(ip, bytes);
    b.def_var(cur[0], ip);
    b.def_var(end[0], e);
    b.ins().jump(loops[0], &[]);

    b.switch_to_block(root_one);
    let e = b.ins().iadd_imm_s(root, VALUE_SIZE as i64);
    b.def_var(cur[0], root);
    b.def_var(end[0], e);
    b.ins().jump(loops[0], &[]);

    // levels
    for i in 0..n_levels {
        let last = i == n_levels - 1;
        let done_target = if i == 0 { ok } else { loops[i - 1] };

        b.switch_to_block(loops[i]);
        let c = b.use_var(cur[i]);
        let en = b.use_var(end[i]);
        let done = b.ins().icmp(IntCC::UnsignedGreaterThanOrEqual, c, en);
        b.ins().brif(done, done_target, &[], bodies[i], &[]);

        b.switch_to_block(bodies[i]);
        let c = b.use_var(cur[i]);
        let t = b.ins().load(types::I8, mf, c, 0);
        let o = b.ins().load(types::I64, mf, c, PAYLOAD);
        let next = b.ins().iadd_imm_s(c, VALUE_SIZE as i64);
        b.def_var(cur[i], next);
        let is_obj = b.ins().icmp_imm_s(IntCC::Equal, t, TAG_OBJECT);
        let rd = b.create_block();
        b.ins().brif(is_obj, rd, &[], deopt, &[]);

        let got = b.create_block();
        if i == fields.len() {
            // the expression level: evaluate `leaf` against the object `o`
            b.switch_to_block(rd);
            let leaf = leaf.expect("expression level without expression");
            let streq_fn = b.ins().iconst(types::I64, str_eq as *const () as usize as i64);
            let mut em = Em {
                b: &mut *b,
                mf,
                deopt,
                vars: helper,
                tmp: tmp_slot,
                field_sig: slow_sig,
                field_fn: helper,
                streq_sig,
                streq_fn,
            };
            let v = em.eval(leaf, Elem { t, p: o, obj: o });
            b.def_var(tv, v.t);
            b.def_var(pv, v.p);
            b.ins().jump(got, &[]);
            b.switch_to_block(got);
            let t = b.use_var(tv);
            let p = b.use_var(pv);
            let is_und = b.ins().icmp_imm_s(IntCC::Equal, t, TAG_UNDEFINED);
            let not_und = b.create_block();
            b.ins().brif(is_und, loops[i], &[], not_und, &[]);
            b.switch_to_block(not_und);
            emit_leaf(b, agg, t, p, count, total, best, loops[i], deopt);
            continue;
        }

        // field read with the inline cache
        b.switch_to_block(rd);
        let shape = b.ins().load(types::I64, mf, o, OBJ_SHAPE);
        let sid = b.ins().load(types::I32, mf, shape, shape_id_offset());
        let cache_addr = b.ins().iconst(types::I64, fields[i].cache.word_ptr() as usize as i64);
        let cw = b.ins().load(types::I64, mf, cache_addr, 0);
        let hi = b.ins().ushr_imm_u(cw, 32);
        let hi32 = b.ins().ireduce(types::I32, hi);
        let slot = b.ins().band_imm_u(cw, 0xffff_ffff);
        let vlen = b.ins().load(types::I64, mf, o, OBJ_VALUES_LEN);
        let vptr = b.ins().load(types::I64, mf, o, OBJ_VALUES_PTR);
        let same = b.ins().icmp(IntCC::Equal, hi32, sid);
        let inb = b.ins().icmp(IntCC::UnsignedLessThan, slot, vlen);
        let hit = b.ins().band(same, inb);
        let fast = b.create_block();
        let slow = b.create_block();
        b.ins().brif(hit, fast, &[], slow, &[]);

        b.switch_to_block(fast);
        let off = b.ins().ishl_imm_u(slot, 4);
        let addr = b.ins().iadd(vptr, off);
        let t2 = b.ins().load(types::I8, mf, addr, 0);
        let p2 = b.ins().load(types::I64, mf, addr, PAYLOAD);
        b.def_var(tv, t2);
        b.def_var(pv, p2);
        b.ins().jump(got, &[]);

        b.switch_to_block(slow);
        let tmp = b.ins().stack_addr(types::I64, tmp_slot, 0);
        let fsp = b.ins().iconst(types::I64, &**&fields[i] as *const FieldSlow as usize as i64);
        b.ins().call_indirect(slow_sig, helper, &[o, fsp, tmp]);
        let t3 = b.ins().load(types::I8, mf, tmp, 0);
        let p3 = b.ins().load(types::I64, mf, tmp, PAYLOAD);
        b.def_var(tv, t3);
        b.def_var(pv, p3);
        b.ins().jump(got, &[]);

        b.switch_to_block(got);
        let t = b.use_var(tv);
        let p = b.use_var(pv);
        let is_und = b.ins().icmp_imm_s(IntCC::Equal, t, TAG_UNDEFINED);
        let not_und = b.create_block();
        b.ins().brif(is_und, loops[i], &[], not_und, &[]);
        b.switch_to_block(not_und);
        if last {
            emit_leaf(b, agg, t, p, count, total, best, loops[i], deopt);
        } else {
            let one = b.create_block();
            let not_obj = b.create_block();
            let is_obj = b.ins().icmp_imm_s(IntCC::Equal, t, TAG_OBJECT);
            b.ins().brif(is_obj, one, &[], not_obj, &[]);

            // an object: a one-item cursor over a stack slot
            b.switch_to_block(one);
            let ss = b.ins().stack_addr(types::I64, slots[i], 0);
            b.ins().store(mf, t, ss, 0);
            b.ins().store(mf, p, ss, PAYLOAD);
            let e = b.ins().iadd_imm_s(ss, VALUE_SIZE as i64);
            b.def_var(cur[i + 1], ss);
            b.def_var(end[i + 1], e);
            b.ins().jump(loops[i + 1], &[]);

            // an array (not a constructed one, not a tuple stream): its items
            b.switch_to_block(not_obj);
            let is_arr = b.ins().icmp_imm_s(IntCC::Equal, t, TAG_ARRAY);
            let arr = b.create_block();
            b.ins().brif(is_arr, arr, &[], deopt, &[]);
            b.switch_to_block(arr);
            let fl = b.ins().load(types::I8, mf, p, ARRAY_FLAGS);
            let bad = b.ins().band_imm_u(fl, (flags::TUPLE | flags::CONS) as i64);
            let arr2 = b.create_block();
            b.ins().brif(bad, deopt, &[], arr2, &[]);
            b.switch_to_block(arr2);
            let ip = b.ins().load(types::I64, mf, p, ARRAY_ITEMS_PTR);
            let len = b.ins().load(types::I64, mf, p, ARRAY_ITEMS_LEN);
            let bytes = b.ins().ishl_imm_u(len, 4);
            let e = b.ins().iadd(ip, bytes);
            b.def_var(cur[i + 1], ip);
            b.def_var(end[i + 1], e);
            b.ins().jump(loops[i + 1], &[]);
        }
    }

    // exits
    b.switch_to_block(ok);
    let tt = b.use_var(total);
    let bb = b.use_var(best);
    let nn = b.use_var(count);
    b.ins().store(mf, tt, outp, 0);
    b.ins().store(mf, bb, outp, 8);
    b.ins().store(mf, nn, outp, 16);
    let z = b.ins().iconst(types::I32, 0);
    b.ins().return_(&[z]);

    b.switch_to_block(deopt);
    let one = b.ins().iconst(types::I32, 1);
    b.ins().return_(&[one]);
}

/// The value at the end of the chain (`t`, `p` = tag and payload) goes to the accumulator
/// (`Acc::add`): undefined is skipped (done by the caller), anything unusual is a deopt.
#[allow(clippy::too_many_arguments)]
fn emit_leaf(
    b: &mut FunctionBuilder<'_>,
    agg: AggKind,
    t: cranelift_codegen::ir::Value,
    p: cranelift_codegen::ir::Value,
    count: Variable,
    total: Variable,
    best: Variable,
    next: cranelift_codegen::ir::Block,
    deopt: cranelift_codegen::ir::Block,
) {
    if agg == AggKind::Count {
        // any defined non-array value counts (functions, regexes, foreign nodes: the Rust code decides)
        let either = super::expr::not_plain(b, t);
        let inc = b.create_block();
        b.ins().brif(either, deopt, &[], inc, &[]);
        b.switch_to_block(inc);
        let n = b.use_var(count);
        let n1 = b.ins().iadd_imm_s(n, 1);
        b.def_var(count, n1);
        b.ins().jump(next, &[]);
        return;
    }
    // finite numbers only
    let is_num = b.ins().icmp_imm_s(IntCC::Equal, t, TAG_NUMBER);
    let num = b.create_block();
    b.ins().brif(is_num, num, &[], deopt, &[]);
    b.switch_to_block(num);
    let x = b.ins().bitcast(types::F64, MemFlagsData::new(), p);
    let ax = b.ins().fabs(x);
    let inf = b.ins().f64const(f64::INFINITY);
    let fin = b.ins().fcmp(FloatCC::LessThan, ax, inf);
    let acc = b.create_block();
    b.ins().brif(fin, acc, &[], deopt, &[]);
    b.switch_to_block(acc);
    let n = b.use_var(count);
    let n1 = b.ins().iadd_imm_s(n, 1);
    b.def_var(count, n1);
    match agg {
        AggKind::Sum | AggKind::Avg => {
            let tt = b.use_var(total);
            let s = b.ins().fadd(tt, x);
            b.def_var(total, s);
        }
        AggKind::Max | AggKind::Min => {
            let cur = b.use_var(best);
            let first = b.ins().icmp_imm_s(IntCC::Equal, n1, 1);
            let (better, tie_bits) =
                if agg == AggKind::Max { (FloatCC::GreaterThan, 0i64) } else { (FloatCC::LessThan, i64::MIN) };
            let gt = b.ins().fcmp(better, x, cur);
            let eq = b.ins().fcmp(FloatCC::Equal, x, cur);
            let bits_ok = b.ins().icmp_imm_s(IntCC::Equal, p, tie_bits);
            let tie = b.ins().band(eq, bits_ok);
            let c1 = b.ins().bor(first, gt);
            let c2 = b.ins().bor(c1, tie);
            let nb = b.ins().select(c2, x, cur);
            b.def_var(best, nb);
        }
        AggKind::Count => unreachable!(),
    }
    b.ins().jump(next, &[]);
}
