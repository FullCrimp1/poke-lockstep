'use strict';
/**
 * Lines up the engine's random draws with Showdown's for one battle, step by step, labelling each
 * draw with what used it: the enclosing Rust function for the engine, the call stack for Showdown.
 * Seeded battles share one random stream, so the first step where the labels disagree is where the
 * engine starts drawing for something Showdown does not (or the reverse).
 *
 * node rng-compare.js <job.json> <engine-trace.txt> [first step] [last step]
 *
 * The engine trace is the stderr of `cargo run -p poke-lockstep-sleek --example replay --features trace-rng`.
 * scripts/rng-diff.sh runs the whole thing.
 */

const fs = require('fs');
const path = require('path');

const ROOT = path.join(__dirname, '..', '..');
const driver = require('./driver');
// The same build the driver loads (in a git worktree, the main checkout's).
const {Gen5RNG} = require(path.join(driver.SHOWDOWN, 'prng'));

const GENERIC = new Set(['sample', 'randomChance', 'random', 'shuffle', 'speedSort']);

function showdownDraws(job, lastStep) {
	const steps = [[]];
	const original = Gen5RNG.prototype.next;
	Gen5RNG.prototype.next = function () {
		const frames = new Error().stack.split('\n').slice(3, 12)
			.map(line => (line.match(/at (?:\w+\.)?(\w+) /) || [])[1])
			.filter(Boolean);
		const useful = frames.findIndex(f => !GENERIC.has(f));
		steps[steps.length - 1].push(frames.slice(Math.max(0, useful - 1), useful + 3).join(' < '));
		return original.call(this);
	};
	try {
		const battle = driver.createBattle(job.setup);
		for (const pair of job.choices.slice(0, lastStep)) {
			// Stop at a choice Showdown rejects: the battles have diverged by then.
			const accepted = battle.sides.every((side, i) =>
				!pair[i] || side.choose(driver.choiceToShowdown(side, pair[i])));
			if (!accepted || !battle.allChoicesDone()) break;
			steps.push([]);
			battle.commitChoices();
		}
	} finally {
		Gen5RNG.prototype.next = original;
	}
	return steps;
}

const functionCache = new Map();
function enclosingFunction(file, line) {
	if (!functionCache.has(file)) {
		const lines = fs.readFileSync(path.join(ROOT, file), 'utf8').split('\n');
		functionCache.set(file, lines.map(l => (l.match(/^\s*(?:pub(?:\([\w:]+\))? )?fn (\w+)/) || [])[1]));
	}
	const names = functionCache.get(file);
	for (let i = line - 1; i >= 0; i--) if (names[i]) return names[i];
	return '?';
}

function engineDraws(traceFile) {
	const steps = [[]];
	for (const line of fs.readFileSync(traceFile, 'utf8').split('\n')) {
		if (line.startsWith('--- step')) {
			steps.push([]);
			continue;
		}
		const match = line.match(/^rng \d+ (\S+):(\d+):\d+/);
		if (match) steps[steps.length - 1].push(enclosingFunction(match[1], Number(match[2])));
	}
	return steps;
}

function main() {
	const [jobFile, traceFile, first = '0', last = '100000'] = process.argv.slice(2);
	const job = JSON.parse(fs.readFileSync(jobFile, 'utf8'));
	const engine = engineDraws(traceFile);
	const showdown = showdownDraws(job, engine.length - 1);
	for (let step = Number(first); step <= Math.min(Number(last), engine.length - 1); step++) {
		const e = engine[step] || [];
		const s = showdown[step] || [];
		const mark = e.length === s.length ? '' : '   <-- different count';
		console.log(`=== step ${step}: engine ${e.length} draws, Showdown ${s.length}${mark}`);
		for (let i = 0; i < Math.max(e.length, s.length); i++) {
			console.log(`  ${String(i).padStart(3)} ${(e[i] || '').padEnd(24)} | ${s[i] || ''}`);
		}
	}
}

main();
