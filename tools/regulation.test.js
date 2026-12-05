'use strict';
// The three readers of data/regulation.json (this one, scripts/regulation.sh, scripts/regulation.py)
// agree, and the pool file they name is the export of that format. The engine's own reader
// (crates/engine/build.rs) is checked by dex.rs's test against the same pool.
const test = require('node:test');
const assert = require('node:assert');
const fs = require('fs');
const path = require('path');
const {execFileSync} = require('child_process');
const reg = require('./regulation');

const ROOT = path.join(__dirname, '..');
const NAMES = ['REGULATION', 'FORMAT', 'BSS_FORMAT', 'BO3_FORMAT', 'OTS_FORMAT', 'OTS_RANDOM_FORMAT'];

test('the pool named is the export of the format', () => {
	const pool = JSON.parse(fs.readFileSync(reg.POOL, 'utf8'));
	assert.strictEqual(pool.meta.format_id, reg.FORMAT);
	assert.ok(fs.existsSync(reg.LEARNSETS), reg.LEARNSETS);
	assert.ok(reg.FORMAT.endsWith(reg.REGULATION) && reg.BSS_FORMAT.endsWith(reg.REGULATION));
});

test('the shell and Python readers give the same ids', () => {
	const shell = execFileSync('bash', ['-c',
		`set -euo pipefail; . scripts/regulation.sh; for n in ${NAMES.join(' ')}; do v=REG_$n; echo "$n=\${!v}"; done; echo "POOL=$REG_POOL"`],
	{cwd: ROOT, encoding: 'utf8'});
	const python = execFileSync('python3', ['scripts/regulation.py'], {cwd: ROOT, encoding: 'utf8'});
	const parse = text => Object.fromEntries(text.trim().split('\n').map(l => l.split('=')));
	const fromShell = parse(shell);
	const fromPython = parse(python);
	for (const name of NAMES) {
		assert.strictEqual(fromShell[name], reg[name], `shell ${name}`);
		assert.strictEqual(fromPython[name], reg[name], `python ${name}`);
	}
	assert.strictEqual(path.join(ROOT, fromShell.POOL), reg.POOL);
	assert.strictEqual(fromPython.POOL, reg.POOL);
});
