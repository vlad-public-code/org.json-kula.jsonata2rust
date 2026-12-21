import com.fasterxml.jackson.databind.JsonNode;
import com.fasterxml.jackson.databind.ObjectMapper;
import com.fasterxml.jackson.databind.node.ObjectNode;
import com.fasterxml.jackson.databind.node.ArrayNode;
import org.json_kula.jsonata_jvm.JsonataExpression;
import org.json_kula.jsonata_jvm.JsonataExpressionFactory;

import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.List;

/**
 * Runs benches/fixtures/cases.json on the Java port (jsonata-jvm-compiler) and prints JSON with the
 * median ns per evaluation, in the same format as benches/ports/bench_js.js.
 *
 *   eval = evaluate(JsonNode) on an already parsed input
 *   e2e  = ObjectMapper.readTree(bytes) + evaluate + writeValueAsBytes(result)
 *
 * Usage: java -cp ... PortBench <fixturesDir> [--out file] [--only substr] [--sample-ms 50] [--samples 15]
 */
public class PortBench {
    static final ObjectMapper M = new ObjectMapper();
    static volatile long sink;

    interface Body { void run() throws Exception; }

    static double[] timeIt(Body b, long sampleMs, int nSamples) throws Exception {
        long warmEnd = System.nanoTime() + 1_000_000_000L; // 1 s warm-up (JIT)
        while (System.nanoTime() < warmEnd) b.run();
        long n = 1;
        for (;;) {
            long t0 = System.nanoTime();
            for (long i = 0; i < n; i++) b.run();
            double ms = (System.nanoTime() - t0) / 1e6;
            if (ms >= sampleMs / 2.0 || n > 10_000_000L) { n = Math.max(1, Math.round(n * (double) sampleMs / Math.max(ms, 0.001))); break; }
            n *= 4;
        }
        double[] per = new double[nSamples];
        for (int s = 0; s < nSamples; s++) {
            long t0 = System.nanoTime();
            for (long i = 0; i < n; i++) b.run();
            per[s] = (System.nanoTime() - t0) / (double) n;
        }
        Arrays.sort(per);
        double med = nSamples % 2 == 1 ? per[nSamples / 2] : (per[nSamples / 2 - 1] + per[nSamples / 2]) / 2;
        return new double[] { med, per[0], n };
    }

    public static void main(String[] args) throws Exception {
        Path fx = Path.of(args[0]);
        String out = null, only = null, emit = null; boolean noTime = false; long sampleMs = 50; int samples = 15;
        for (int i = 1; i < args.length; i += 2) {
            switch (args[i]) {
                case "--out" -> out = args[i + 1];
                case "--emit-dir" -> emit = args[i + 1];
                case "--no-time" -> { noTime = true; i--; }
                case "--only" -> only = args[i + 1];
                case "--sample-ms" -> sampleMs = Long.parseLong(args[i + 1]);
                case "--samples" -> samples = Integer.parseInt(args[i + 1]);
                default -> throw new IllegalArgumentException(args[i]);
            }
        }
        JsonNode cases = M.readTree(fx.resolve("cases.json").toFile());
        ObjectNode root = M.createObjectNode();
        root.put("lib", "jsonata-jvm-compiler " + System.getProperty("portbench.libversion", "?"));
        root.put("java", System.getProperty("java.version") + " " + System.getProperty("java.vm.name"));
        root.put("date", java.time.Instant.now().toString());
        ArrayNode results = root.putArray("results");
        for (JsonNode c : cases) {
            String id = c.get("id").asText();
            if (only != null && !id.contains(only)) continue;
            ObjectNode rec = results.addObject();
            rec.put("case", id);
            rec.put("group", c.get("group").asText());
            try {
                String expr = c.has("expr_file")
                        ? Files.readString(fx.resolve(c.get("expr_file").asText()), StandardCharsets.UTF_8)
                        : c.get("expr").asText();
                byte[] bytes = Files.readAllBytes(fx.resolve("inputs").resolve(c.get("input").asText() + ".json"));
                JsonNode input = M.readTree(bytes);
                JsonataExpressionFactory f = new JsonataExpressionFactory();
                long t0 = System.nanoTime();
                JsonataExpression ex = f.compile(expr);
                rec.put("compile_ns_first", System.nanoTime() - t0);
                List<Long> cs = new ArrayList<>();
                for (int i = 0; i < 20; i++) { long a = System.nanoTime(); new JsonataExpressionFactory().compile(expr); cs.add(System.nanoTime() - a); }
                Collections.sort(cs);
                rec.put("compile_ns", cs.get(cs.size() / 2));
                JsonNode res = ex.evaluate(input);
                Path expP = fx.resolve("expected").resolve(id.replace("/", "__") + ".json");
                String exp = Files.readString(expP, StandardCharsets.UTF_8);
                JsonNode expected = exp.isEmpty() ? null : M.readTree(exp);
                JsonNode gotN = res == null || res.isMissingNode() ? null : M.readTree(M.writeValueAsBytes(res));
                boolean ok = expected == null ? gotN == null : numEq(expected, gotN);
                rec.put("match", ok);
                if (!ok) { rec.put("error", "output differs from expected"); System.err.println("MISMATCH " + id + " got " + trunc(String.valueOf(gotN))); continue; }
                if (emit != null) Files.write(Path.of(emit, id.replace("/", "__") + ".json"), gotN == null ? new byte[0] : M.writeValueAsBytes(res));
                if (noTime) continue;
                double[] ev = timeIt(() -> { JsonNode r = ex.evaluate(input); sink += r == null ? 0 : 1; }, sampleMs, samples);
                rec.put("eval_median_ns", ev[0]); rec.put("eval_min_ns", ev[1]); rec.put("eval_iters_per_sample", (long) ev[2]);
                double[] e2 = timeIt(() -> { JsonNode in = M.readTree(bytes); JsonNode r = ex.evaluate(in); sink += M.writeValueAsBytes(r).length; }, sampleMs, samples);
                rec.put("e2e_median_ns", e2[0]); rec.put("e2e_min_ns", e2[1]); rec.put("e2e_iters_per_sample", (long) e2[2]);
                System.err.println(id + " " + String.format("%.1f us", ev[0] / 1000));
            } catch (Throwable t) {
                rec.put("error", t.toString());
                System.err.println(id + " ERROR " + t);
            }
        }
        String json = M.writerWithDefaultPrettyPrinter().writeValueAsString(root);
        if (out != null) Files.writeString(Path.of(out), json); else System.out.println(json);
    }

    static String trunc(String s) { return s.length() > 200 ? s.substring(0, 200) + "..." : s; }

    /** Deep equality where numbers compare by double value (JSON has one number type). */
    static boolean numEq(JsonNode a, JsonNode b) {
        if (a == null || b == null) return a == b;
        if (a.isNumber() && b.isNumber()) return a.asDouble() == b.asDouble();
        if (a.getNodeType() != b.getNodeType()) return false;
        if (a.isArray()) {
            if (a.size() != b.size()) return false;
            for (int i = 0; i < a.size(); i++) if (!numEq(a.get(i), b.get(i))) return false;
            return true;
        }
        if (a.isObject()) {
            if (a.size() != b.size()) return false;
            var it = a.fieldNames();
            while (it.hasNext()) { String k = it.next(); if (!numEq(a.get(k), b.get(k))) return false; }
            return true;
        }
        return a.equals(b);
    }
}
