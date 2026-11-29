// Analyze measure.mjs output: per project and arm, median wall / instructions / peak tree RSS, paired ratio
// tip/arm (median of per-round ratios), and output identity against the tip.
import fs from "node:fs";
const rows = fs.readFileSync(process.argv[2], "utf8").trim().split("\n").map((l) => JSON.parse(l));
const med = (a) => { const s = [...a].sort((x, y) => x - y); const n = s.length; return n % 2 ? s[(n - 1) / 2] : (s[n / 2 - 1] + s[n / 2]) / 2; };
const projects = [...new Set(rows.map((r) => r.project))];
const arms = [...new Set(rows.map((r) => r.arm))];
console.log("| project | arm | wall s | speedup vs tip (paired) | instructions | peak tree RSS MB | RSS vs tip | output = tip |");
console.log("|---|---|---|---|---|---|---|---|");
const speed = {};
for (const p of projects) {
    const tip = rows.filter((r) => r.project === p && r.arm === "tip");
    const tipByRound = Object.fromEntries(tip.map((r) => [r.round, r]));
    for (const a of arms) {
        const rs = rows.filter((r) => r.project === p && r.arm === a);
        const ratio = med(rs.map((r) => tipByRound[r.round].wall / r.wall));
        const rss = med(rs.map((r) => r.peak_rss_kb)) / 1024;
        const tipRss = med(tip.map((r) => r.peak_rss_kb)) / 1024;
        const same = rs.every((r) => r.sha === tip[0].sha && r.exit === tip[0].exit);
        (speed[a] ??= []).push(ratio);
        console.log(`| ${p} | ${a} | ${med(rs.map((r) => r.wall)).toFixed(2)} | ${ratio.toFixed(2)}x | ${(med(rs.map((r) => r.instructions)) / 1e9).toFixed(1)}G | ${rss.toFixed(0)} | ${((rss / tipRss - 1) * 100).toFixed(0)}% | ${same ? "yes" : "**NO**"} |`);
    }
}
console.log("");
for (const [a, rs] of Object.entries(speed)) console.log(`geomean speedup ${a}: ${Math.exp(rs.reduce((s, x) => s + Math.log(x), 0) / rs.length).toFixed(2)}x over ${rs.length} projects`);
