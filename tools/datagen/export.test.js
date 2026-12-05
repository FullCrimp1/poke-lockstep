'use strict';
// Run with: node --test tools/datagen/*.test.js
const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('fs');
const os = require('os');
const path = require('path');
const {exportFormat, exportMod, exportAllPools, MODS} = require('./export');

const {FORMAT} = require('../regulation');
const DATA = path.join(__dirname, '..', '..', 'crates', 'engine', 'data');
const ALL = path.join(__dirname, '..', '..', 'crates', 'engine-all', 'data');

function exportToTemp() {
	const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'datagen-'));
	return {dir, result: exportFormat(FORMAT, dir)};
}

test('the Reg M-D legal pool matches the scope measured for the report', () => {
	const {result} = exportToTemp();
	assert.deepEqual(result.counts, {
		legal_species: 319,
		battle_only_formes: 95,
		moves: 520,
		scripted_moves: 233,
		abilities: 227,
		scripted_abilities: 221,
		items: 178,
		scripted_items: 171,
	});
});

test('the committed data files match a fresh export from the pinned Showdown', () => {
	const {dir, result} = exportToTemp();
	for (const file of result.files) {
		const committed = path.join(DATA, path.basename(file));
		assert.ok(
			fs.readFileSync(committed, 'utf8') === fs.readFileSync(file, 'utf8'),
			`${path.basename(file)} is stale: run node tools/datagen/export.js`
		);
	}
	fs.rmSync(dir, {recursive: true});
});

test('every mod\'s whole dex in data/all matches a fresh export (engine-all)', () => {
	const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'datagen-all-'));
	const files = [...MODS.flatMap(mod => exportMod(mod, dir).files), ...exportAllPools(dir).flatMap(pool => pool.files)];
	for (const file of files) {
		const committed = path.join(ALL, 'all', path.basename(file));
		assert.ok(
			fs.readFileSync(committed, 'utf8') === fs.readFileSync(file, 'utf8'),
			`all/${path.basename(file)} is stale: run node tools/datagen/export.js --mod all`
		);
	}
});

test('the champions whole dex holds the Reg M-C pool with the same data', () => {
	const read = file => JSON.parse(fs.readFileSync(path.join(ALL, file), 'utf8'));
	const whole = read('all/champions.json');
	// engine-all's copy of the pool, from the same Showdown pin as the whole dex.
	const pool = read('all/gen9championsvgc2026regmc.json');
	// Fields the whole dexes keep and the pool's file drops as noise: Eviolite's nfe, the
	// Mega Stones' itemUser and the moves' zMove.
	const strip = ({nfe, itemUser, zMove, ...rest}) => rest;
	for (const kind of ['species', 'moves', 'abilities', 'items']) {
		const byId = new Map(whole[kind].map(entry => [entry.id, entry]));
		for (const entry of pool[kind]) {
			assert.ok(byId.has(entry.id), `${kind} ${entry.id} missing`);
			assert.deepEqual(strip(byId.get(entry.id)), strip(entry), `${kind} ${entry.id}`);
		}
	}
	for (const key of ['struggle', 'natures', 'types', 'damage_taken', 'effect_immunities']) {
		assert.deepEqual(whole[key], pool[key], key);
	}
});

test('a whole dex keeps what its gen has and nothing later', () => {
	const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'datagen-all-'));
	exportMod('gen1', dir);
	const gen1 = JSON.parse(fs.readFileSync(path.join(dir, 'gen1.json'), 'utf8'));
	assert.equal(gen1.species.length, 151);
	assert.ok(!gen1.types.includes('Dark') && !gen1.types.includes('Steel'));
	assert.ok(!gen1.species.some(s => s.id === 'missingno'));
	exportMod('gen9', dir);
	const gen9 = JSON.parse(fs.readFileSync(path.join(dir, 'gen9.json'), 'utf8'));
	const ids = new Set(gen9.moves.map(m => m.id));
	// National Dex needs past moves (Hidden Power, Z-Moves); CAP and Let's Go moves stay out.
	assert.ok(ids.has('hiddenpower') && ids.has('breakneckblitz'));
	assert.ok(!ids.has('paleowave') && !ids.has('zippyzap'));
});
