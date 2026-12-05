#!/usr/bin/env node
/**
 * Writes the sample teams the engines' tests play with: teams of six from Showdown's own
 * generator for "[Gen 9 Champions] Roster Ranch Rumble" (rental sets from Pokémon Champions, level
 * 50, with stat points, natures and Mega Stones), each kept only when Showdown's validator accepts
 * it in every format named.
 *
 *     node tools/datagen/sample-teams.js OUTDIR [COUNT] [FORMAT...]
 *
 * COUNT teams (64 by default) go to OUTDIR/pastes/rrr-<seed>.txt, the first half listed in
 * OUTDIR/dev.txt and the rest in OUTDIR/holdout.txt (`teams::sample_teams`). The formats default
 * to the Champions VGC formats both engines play (gen9championsvgc2026regmd for sleek,
 * gen9championsvgc2026regmc for engine-all). The same Showdown build and arguments give the
 * same files.
 */
'use strict';

const fs = require('fs');
const path = require('path');
const {showdownRoot} = require('../showdown-root');

const GENERATOR = 'gen9championsrosterranchrumble';
const DEFAULT_FORMATS = ['gen9championsvgc2026regmd', 'gen9championsvgc2026regmc'];

function sampleTeams(count, formats, dist = path.join(showdownRoot('sleek'), 'dist')) {
	const {Dex, Teams, TeamValidator} = require(path.join(dist, 'sim'));
	const validators = formats.map(f => TeamValidator.get(f));
	const teams = [];
	for (let seed = 1; teams.length < count; seed++) {
		if (seed > count * 50) throw new Error(`FAILED: only ${teams.length} legal teams in ${seed - 1} seeds`);
		const roster = Teams.generate(GENERATOR, {seed: [0, 0, 0, seed]});
		// The first six whose species and items are all different (VGC's clauses), then the
		// validators' word on the six.
		const team = [];
		const species = new Set();
		const items = new Set();
		for (const set of roster) {
			const name = set.species.split('-')[0];
			if (species.has(name) || (set.item && items.has(set.item))) continue;
			if (validators.some(v => v.validateTeam([set], {skipSets: {}})?.some(p => !/at least|team/i.test(p)))) continue;
			team.push(set);
			species.add(name);
			if (set.item) items.add(set.item);
			if (team.length === 6) break;
		}
		if (team.length < 6) continue;
		if (validators.some(v => v.validateTeam(team))) continue;
		// The rental data spells a few moves its own way ("Will-o-Wisp", "U-Turn"), which
		// Showdown's import keeps; write the dex's names.
		for (const set of team) set.moves = set.moves.map(m => Dex.moves.get(m).name);
		teams.push({id: `rrr-${seed}`, text: Teams.export(team)});
	}
	return teams;
}

function writeSampleTeams(outDir, count = 64, formats = DEFAULT_FORMATS) {
	const teams = sampleTeams(count, formats);
	fs.mkdirSync(path.join(outDir, 'pastes'), {recursive: true});
	for (const team of teams) fs.writeFileSync(path.join(outDir, 'pastes', `${team.id}.txt`), team.text);
	const ids = teams.map(t => t.id).sort();
	const half = Math.ceil(ids.length / 2);
	fs.writeFileSync(path.join(outDir, 'dev.txt'), ids.slice(0, half).join('\n') + '\n');
	fs.writeFileSync(path.join(outDir, 'holdout.txt'), ids.slice(half).join('\n') + '\n');
	return teams;
}

module.exports = {sampleTeams, writeSampleTeams};

if (require.main === module) {
	const [outDir, count, ...formats] = process.argv.slice(2);
	if (!outDir) {
		console.error('usage: node tools/datagen/sample-teams.js OUTDIR [COUNT] [FORMAT...]');
		process.exit(2);
	}
	const teams = writeSampleTeams(outDir, count ? Number(count) : 64, formats.length ? formats : DEFAULT_FORMATS);
	console.log(`${teams.length} teams in ${outDir}`);
}
