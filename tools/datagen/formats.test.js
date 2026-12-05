'use strict';
// Run with: node --test tools/datagen/*.test.js
const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('fs');
const os = require('os');
const path = require('path');
const {exportFormats} = require('./formats');

test('data/all/formats.json matches a fresh export from the pinned Showdown', () => {
	const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'datagen-formats-'));
	const {file} = exportFormats(dir);
	const committed = path.join(__dirname, '..', '..', 'crates', 'engine-all', 'data', 'all', 'formats.json');
	assert.ok(
		fs.readFileSync(committed, 'utf8') === fs.readFileSync(file, 'utf8'),
		'all/formats.json is stale: run node tools/datagen/formats.js'
	);
});

test('the scope keeps the normal formats and leaves out the rest', () => {
	const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'datagen-formats-'));
	const ids = new Set(exportFormats(dir).formats.map(f => f.id));
	for (const id of ['gen1ou', 'gen6vgc2016', 'gen9randombattle', 'gen9nationaldex', 'gen3doublesou',
		'gen9challengecup1v1', 'gen4platinumou', 'gen9championsvgc2026regmc', 'gen9championsou',
		'gen9championsrandombattle', 'gen9championscustomgame', 'gen9championsnatdexdraft']) {
		assert.ok(ids.has(id), id);
	}
	for (const id of ['gen9balancedhackmons', 'gen9cap', 'gen9triples', 'gen9freeforall',
		'gen9almostanyability', 'gen8bdspou', 'gen7letsgoou', 'gen1stadiumou', 'gen9hackmonscup',
		'gen9championsvgc2026regmb', 'gen9champions4v4doublesuu']) {
		assert.ok(!ids.has(id), id);
	}
});

test('Champions rules are read from the champions mod', () => {
	const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'datagen-formats-'));
	const byId = new Map(exportFormats(dir).formats.map(f => [f.id, f]));
	// Level Clause Mod exists only in the champions mod (its statModify reads it).
	assert.deepEqual(byId.get('gen9championsrandombattle').battle_rules,
		['illusionlevelmod', 'levelclausemod', 'sleepclausemod']);
	// The champions mod's NatDex Mod has an onBegin since 7aa073fb2 (Megas, Primals and Ultra Necrozma
	// cannot Terastallize; Champions has no Terastallization anyway), so it is a battle rule there too.
	assert.ok(byId.get('gen9championsnatdexdraft').battle_rules.includes('natdexmod'));
	assert.ok(byId.get('gen9nationaldex').battle_rules.includes('natdexmod'));
});
