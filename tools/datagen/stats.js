'use strict';
/**
 * Stored stats as the pinned Showdown computes them, for engine-all's stat formula to be checked
 * against (crates/engine-all/tests/stats_vs_showdown.rs).
 *
 *   node tools/datagen/stats.js
 *
 * Writes crates/engine-all/tests/stats_vs_showdown.json: random sets (species from the mod's
 * data/all file, levels 1 to 100, EVs 0 to 255, IVs 0 to 31, any nature, also in gens 1-2, where
 * the battle still applies a nature the validator would have removed) put into a battle of a
 * format on each mod, one case per line:
 * [mod, species, level, nature, [evs], [ivs], [hp, atk, def, spa, spd, spe]], the stats being the
 * Pokémon's baseMaxhp and baseStoredStats once the battle has built it. Seeded, so a re-run
 * writes the same file unless Showdown changed.
 */

const fs = require('fs');
const path = require('path');

const ROOT = path.join(__dirname, '..', '..');
// engine-all's Showdown pin (vendor/showdown-all).
const SHOWDOWN = require('../showdown-root').showdownRoot('all');
const {Battle, Dex} = require(path.join(SHOWDOWN, 'dist', 'sim'));

const FIXTURE = path.join(ROOT, 'crates', 'engine-all', 'tests', 'stats_vs_showdown.json');

/** Each mod's format, data file and number of sets: the gens whose formulas differ get more. */
const CASES = [
	{mod: 'gen1', format: 'gen1ou', data: 'all/gen1.json', count: 120},
	{mod: 'gen2', format: 'gen2ou', data: 'all/gen2.json', count: 120},
	{mod: 'gen3', format: 'gen3ou', data: 'all/gen3.json', count: 120},
	{mod: 'gen4', format: 'gen4ou', data: 'all/gen4.json', count: 24},
	{mod: 'gen5', format: 'gen5ou', data: 'all/gen5.json', count: 24},
	{mod: 'gen6', format: 'gen6ou', data: 'all/gen6.json', count: 24},
	{mod: 'gen7', format: 'gen7ou', data: 'all/gen7.json', count: 24},
	{mod: 'gen8', format: 'gen8ou', data: 'all/gen8.json', count: 24},
	{mod: 'gen9', format: 'gen9ou', data: 'all/gen9.json', count: 120},
	// Champions' own statModify (stat points; level and IVs unused).
	{mod: 'champions', format: 'gen9championsvgc2026regmc', data: 'all/gen9championsvgc2026regmc.json', count: 24},
	// Champions' Level Clause Mod (its Random Battles): the mainline formula at any level, from
	// stat points, IVs read as 31 whatever the set says.
	{mod: 'championsrandom', format: 'gen9championsrandombattle', data: 'all/gen9championsvgc2026regmc.json', count: 24},
];

/** A small seeded generator (mulberry32), so the file only changes when Showdown does. */
function generator(seed) {
	let a = seed >>> 0;
	return n => {
		a = (a + 0x6d2b79f5) >>> 0;
		let t = a;
		t = Math.imul(t ^ (t >>> 15), t | 1);
		t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
		return Math.floor((((t ^ (t >>> 14)) >>> 0) / 4294967296) * n);
	};
}

const STATS = ['hp', 'atk', 'def', 'spa', 'spd', 'spe'];

function cases({mod, format, data, count}, random) {
	const species = JSON.parse(fs.readFileSync(path.join(ROOT, 'crates', 'engine-all', 'data', data), 'utf8')).species
		.map(s => s.name).sort();
	const natures = Dex.natures.all().map(n => n.name).sort();
	const sets = [];
	for (let i = 0; i < count; i++) {
		// Shedinja first where it exists: its HP is always 1 (species.maxHP).
		const name = i === 0 && species.includes('Shedinja') ? 'Shedinja' : species[random(species.length)];
		const champions = mod === 'champions';
		const statPoints = mod.startsWith('champions');
		sets.push({
			name: name, species: name, ability: '', item: '', moves: ['Tackle'],
			nature: natures[random(natures.length)],
			level: champions ? 50 : 1 + random(100),
			evs: Object.fromEntries(STATS.map(s => [s, random(statPoints ? 33 : 256)])),
			ivs: Object.fromEntries(STATS.map(s => [s, champions ? 31 : random(32)])),
		});
	}
	const out = [];
	for (let start = 0; start < sets.length; start += 6) {
		const team = sets.slice(start, start + 6);
		const battle = new Battle({formatid: format});
		// Copies: the Pokemon constructor rewrites the set's IVs in place (gens 1-2: `&= 30`).
		const copy = set => structuredClone(set);
		battle.setPlayer('p1', {name: 'p1', team: team.map(copy)});
		battle.setPlayer('p2', {name: 'p2', team: sets.slice(0, 1).map(copy)});
		battle.sides[0].pokemon.forEach((pokemon, k) => {
			const set = team[k];
			const stored = pokemon.baseStoredStats;
			out.push([
				mod, set.species, set.level, set.nature,
				STATS.map(s => set.evs[s]), STATS.map(s => set.ivs[s]),
				[pokemon.baseMaxhp, stored.atk, stored.def, stored.spa, stored.spd, stored.spe],
			]);
		});
	}
	return out;
}

/** The fixture's text. */
function fixture() {
	const random = generator(20261029);
	const lines = CASES.flatMap(c => cases(c, random)).map(c => JSON.stringify(c));
	return `[\n${lines.join(',\n')}\n]\n`;
}

module.exports = {fixture, FIXTURE};

if (require.main === module) {
	fs.writeFileSync(FIXTURE, fixture());
	console.log(`wrote ${path.relative(ROOT, FIXTURE)}`);
}
