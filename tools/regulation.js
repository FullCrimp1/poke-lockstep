'use strict';
/**
 * The regulation sleek plays, read from data/regulation.json: the one place it is set (to
 * switch regulations, change it there and rebuild). The engine reads the same file at build time
 * (crates/engine/build.rs: engine::FORMAT), and scripts/regulation.sh and scripts/regulation.py
 * derive the same ids from it.
 *
 *   const reg = require('../regulation');   // from tools/<tool>/
 *   reg.FORMAT        // 'gen9championsvgc2026regmd'
 *   reg.BSS_FORMAT    // 'gen9championsbssregmd'
 *   reg.BO3_FORMAT, reg.OTS_FORMAT, reg.OTS_RANDOM_FORMAT   // Showdown's ladder formats
 *   reg.POOL, reg.LEARNSETS   // absolute paths of the exported pool
 */
const fs = require('fs');
const path = require('path');

const ROOT = path.join(__dirname, '..');
const FILE = path.join(ROOT, 'crates', 'engine', 'data', 'regulation.json');
const raw = JSON.parse(fs.readFileSync(FILE, 'utf8'));
for (const key of ['regulation', 'vgc_prefix', 'bss_prefix']) {
	if (typeof raw[key] !== 'string' || !/^[a-z0-9]+$/.test(raw[key])) {
		throw new Error(`${FILE}: "${key}" must be a Showdown id (lower-case letters and digits)`);
	}
}
const FORMAT = raw.vgc_prefix + raw.regulation;

module.exports = {
	REGULATION: raw.regulation,
	FORMAT,
	BSS_FORMAT: raw.bss_prefix + raw.regulation,
	BO3_FORMAT: FORMAT + 'bo3',
	OTS_FORMAT: FORMAT + 'ots',
	OTS_RANDOM_FORMAT: FORMAT + 'otsrandom',
	POOL: path.join(ROOT, 'crates', 'engine', 'data', FORMAT + '.json'),
	LEARNSETS: path.join(ROOT, 'crates', 'engine', 'data', FORMAT + '.learnsets.json'),
};
