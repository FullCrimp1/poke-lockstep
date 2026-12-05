'use strict';
// Run with: node --test tools/showdown-driver
const test = require('node:test');
const assert = require('node:assert/strict');
const {run, validate, randteam, toShowdownSet} = require('./driver');
const {FORMAT} = require('../regulation');

const set = (species, ability, item, moves, nature = 'Hardy') => ({species, ability, item, moves, nature});

const TEAM = [
	set('Incineroar', 'Intimidate', 'Sitrus Berry', ['Fake Out', 'Flare Blitz', 'Knock Off', 'Parting Shot']),
	set('Garchomp', 'Rough Skin', 'Life Orb', ['Earthquake', 'Dragon Claw', 'Rock Slide', 'Protect'], 'Jolly'),
	set('Gyarados', 'Moxie', 'Leftovers', ['Waterfall', 'Dragon Dance', 'Protect', 'Thunder Wave'], 'Adamant'),
	set('Sylveon', 'Pixilate', 'Choice Specs', ['Hyper Voice', 'Shadow Ball', 'Quick Attack', 'Moonblast'], 'Modest'),
	set('Kingambit', 'Defiant', 'Black Glasses', ['Kowtow Cleave', 'Sucker Punch', 'Iron Head', 'Protect'], 'Adamant'),
	set('Venusaur', 'Chlorophyll', 'Focus Sash', ['Sleep Powder', 'Giga Drain', 'Sludge Bomb', 'Protect'], 'Modest'),
];

const setup = (mode, extra = {}) => ({
	format: FORMAT,
	chance: {mode, ...extra},
	teams: [TEAM, TEAM],
});

const move = (index, target = 0) => ({move: {index, target, gimmick: 'none'}});
const team = (...indices) => ({team: indices});
const slots = (a, b) => ({slots: [a, b]});

// Both lead Garchomp (team index 1) and Gyarados (team index 2). Garchomp uses Dragon Claw on the
// foe's Gyarados (right slot, a neutral hit that never knocks out); Gyarados uses Dragon Dance.
const OPENING = [
	[team(1, 2, 0, 3), team(1, 2, 0, 3)],
	[slots(move(1, 2), move(1)), slots(move(1, 2), move(1))],
];

test('the first decision is team preview, then a turn', () => {
	const out = run({setup: setup('min'), choices: OPENING.slice(0, 1)});
	assert.equal(out.error, null);
	assert.deepEqual(out.decisions, ['team_preview', 'turn']);
	assert.equal(out.dumps[0].turn, 0);
	assert.equal(out.dumps[1].turn, 1);
});

test('dumps key Pokémon by submitted team index and track active slots', () => {
	const out = run({setup: setup('min'), choices: OPENING.slice(0, 1)});
	const before = out.dumps[0].sides[0];
	const after = out.dumps[1].sides[0];
	assert.deepEqual(Object.keys(before.pokemon), ['0', '1', '2', '3', '4', '5']);
	// Only the four brought Pokémon remain after team preview.
	assert.deepEqual(Object.keys(after.pokemon).sort(), ['0', '1', '2', '3']);
	assert.deepEqual(after.active, [1, 2]);
	assert.equal(after.pokemon['1'].species, 'garchomp');
});

test('forced modes are deterministic', () => {
	for (const mode of ['min', 'max']) {
		const a = run({setup: setup(mode), choices: OPENING});
		const b = run({setup: setup(mode), choices: OPENING});
		assert.equal(a.error, null);
		assert.deepEqual(a.dumps, b.dumps);
	}
});

test('min mode rolls higher damage than max mode', () => {
	const hpAfter = mode => run({setup: setup(mode), choices: OPENING}).dumps[2].sides[1].pokemon['2'].hp;
	assert.ok(hpAfter('min') < hpAfter('max'), `min ${hpAfter('min')} vs max ${hpAfter('max')}`);
});

test('a switch choice refers to the submitted team index', () => {
	const choices = [
		OPENING[0],
		[slots({switch: {team_index: 3}}, move(1)), slots(move(3), move(2))],
	];
	const out = run({setup: setup('min'), choices});
	assert.equal(out.error, null);
	assert.deepEqual(out.dumps[2].sides[0].active, [3, 2]);
});

test('seeded mode runs and is reproducible', () => {
	const a = run({setup: setup('seeded', {seed: 12345}), choices: OPENING});
	const b = run({setup: setup('seeded', {seed: 12345}), choices: OPENING});
	assert.equal(a.error, null);
	assert.deepEqual(a.dumps, b.dumps);
});

test('the log is player 1\'s view: exact HP for p1, percentages for p2', () => {
	const out = run({setup: setup('seeded', {seed: 12345}), choices: OPENING, log: true});
	assert.equal(out.error, null);
	assert.ok(!out.log.some(l => l.startsWith('|split|')));
	assert.ok(out.log.includes('|turn|2'));
	const damage = out.log.filter(l => l.startsWith('|-damage|'));
	assert.ok(damage.some(l => /^\|-damage\|p1[ab]: [^|]*\|\d+\/(?!100\b)\d+/.test(l)));
	assert.ok(damage.some(l => /^\|-damage\|p2[ab]: [^|]*\|\d+\/100\b/.test(l)));
	assert.equal(run({setup: setup('min'), choices: OPENING}).log, undefined);
});

test('a rejected choice is reported and earlier dumps are kept', () => {
	const out = run({setup: setup('min'), choices: [OPENING[0], [slots(move(7, 1), move(1)), OPENING[1][1]]]});
	assert.match(out.error, /rejected/);
	assert.equal(out.dumps.length, 2);
});

// A legal team: one of the sample teams.
const sp = (hp, atk, def, spa, spd, spe) => ({hp, atk, def, spa, spd, spe});
const LEGAL = [
	{...set('Excadrill', 'Sand Rush', 'Focus Sash', ['Iron Head', 'High Horsepower', 'Rock Slide', 'Protect'], 'Jolly'), stat_points: sp(2, 32, 0, 0, 0, 32)},
	{...set('Salamence-Mega', 'Intimidate', 'Salamencite', ['Hyper Voice', 'Draco Meteor', 'Flamethrower', 'Protect'], 'Timid'), stat_points: sp(5, 0, 0, 15, 14, 32), level: 51},
	{...set('Tyranitar', 'Sand Stream', 'Tyranitarite', ['Rock Slide', 'Knock Off', 'Low Kick', 'Protect'], 'Jolly'), stat_points: sp(8, 26, 0, 0, 0, 32)},
	{...set('Indeedee', 'Psychic Surge', 'Choice Scarf', ['Expanding Force', 'Mystical Fire', 'Trick', 'Protect'], 'Modest'), stat_points: sp(2, 0, 0, 32, 0, 32)},
	{...set('Corviknight', 'Mirror Armor', 'Psychic Seed', ['Brave Bird', 'Power Trip', 'Bulk Up', 'Roost'], 'Adamant'), stat_points: sp(21, 13, 3, 0, 11, 18)},
	{...set('Sneasler', 'Unburden', 'White Herb', ['Dire Claw', 'Close Combat', 'Coaching', 'Protect'], 'Adamant'), stat_points: sp(2, 32, 0, 0, 0, 32)},
];

test('the validator accepts a legal team and starts a Mega forme as its base', () => {
	const out = validate({format: FORMAT, team: LEGAL});
	assert.equal(out.problems, null);
	assert.equal(out.team[1].species, 'Salamence');
	assert.equal(out.team[1].level, 50);
	assert.deepEqual(out.team[0], {...LEGAL[0], level: 50, gender: null});
});

test('the validator reports an illegal set, and reads exported text', () => {
	const out = validate({format: FORMAT, text: 'Excadrill @ Focus Sash\nAbility: Sand Rush\nEVs: 33 HP\n- Iron Head'});
	assert.ok(out.problems.some(p => p.includes('more than 32 Stat Points')), out.problems.join('; '));
	assert.equal(out.team[0].species, 'Excadrill');
});

test('random formats: seeded teams from Showdown\'s generator, and battles with them start', () => {
	for (const format of ['gen9randombattle', 'gen1randombattle', 'gen9battlefactory', 'gen9randomdoublesbattle']) {
		const team = randteam({format, seed: [1, 2, 3, 4]});
		assert.equal(team.length, 6, format);
		// Outside Champions, a set's EVs are EVs, not stat points.
		assert.ok(team.every(s => s.evs && Object.values(s.stat_points).every(v => v === 0)), format);
		assert.deepEqual(randteam({format, seed: [1, 2, 3, 4]}), team, `${format} is deterministic`);
		assert.notDeepEqual(randteam({format, seed: [4, 3, 2, 1]}), team, `${format} depends on the seed`);
		const other = randteam({format, seed: [5, 6, 7, 8]});
		const result = run({setup: {format, chance: {mode: 'seeded', seed: 7}, teams: [team, other]}, choices: []});
		assert.equal(result.error, null, format);
		// Random Battle has no team preview; Battle Factory does (its onBegin needs the generator).
		const preview = format === 'gen9battlefactory';
		assert.equal(result.decisions[0], preview ? 'team_preview' : 'turn', format);
	}
	assert.throws(() => randteam({format: 'gen9randombattle', seed: 7}), /four numbers/);
});

test('Draft Factory: Tera Captains and the level reach the engine and go back, with team preview', () => {
	const format = 'gen9draftfactory';
	const sets = randteam({format, seed: [1, 2, 3, 4]});
	// The generator marks its captains (teraCaptain) and leaves the level out (the Pokemon
	// constructor's 100).
	const captains = sets.map(s => !!s.tera_captain);
	assert.ok(captains.some(c => c) && captains.some(c => !c), JSON.stringify(captains));
	assert.ok(sets.every(s => s.level === 100));
	assert.ok(sets.every(s => s.tera_captain === true || !('tera_captain' in s)));
	assert.deepEqual(sets.map(s => !!toShowdownSet(s).teraCaptain), captains);
	const other = randteam({format, seed: [5, 6, 7, 8]});
	// '!Team Preview', but the format's own onTeamPreview asks for it; then only captains can
	// Terastallize (its onBegin).
	const out = run({setup: {format, chance: {mode: 'min'}, teams: [sets, other]}, choices: [[team(0, 1, 2, 3, 4, 5), team(0, 1, 2, 3, 4, 5)]]});
	assert.equal(out.error, null);
	assert.deepEqual(out.decisions.slice(0, 2), ['team_preview', 'turn']);
	const pokemon = out.dumps[1].sides[0].pokemon;
	assert.deepEqual(sets.map((_, i) => !!pokemon[i].can_terastallize), captains);
});

test('a set without extras goes to Showdown as before: stat points as EVs, IVs 31, level 50', () => {
	const out = toShowdownSet({...set('Excadrill', 'Sand Rush', null, ['Iron Head']), stat_points: sp(2, 32, 0, 0, 0, 32), level: 0});
	assert.deepEqual(out.evs, sp(2, 32, 0, 0, 0, 32));
	assert.deepEqual(out.ivs, sp(31, 31, 31, 31, 31, 31));
	assert.equal(out.level, 50);
	for (const key of ['teraType', 'gigantamax', 'dynamaxLevel', 'happiness', 'hpType']) assert.ok(!(key in out), key);
});

test('a set\'s extras reach Showdown', () => {
	const out = toShowdownSet({
		...set('Urshifu-Rapid-Strike', 'Unseen Fist', 'Life Orb', ['Surging Strikes']), level: 100,
		stat_points: sp(1, 1, 1, 1, 1, 1), evs: sp(4, 252, 0, 0, 0, 252), ivs: sp(31, 31, 31, 0, 31, 30),
		tera_type: 'Water', gigantamax: true, dynamax_level: 0, happiness: 0, hidden_power_type: 'Ice',
	});
	assert.deepEqual(out.evs, sp(4, 252, 0, 0, 0, 252));
	assert.deepEqual(out.ivs, sp(31, 31, 31, 0, 31, 30));
	assert.deepEqual(
		[out.teraType, out.gigantamax, out.dynamaxLevel, out.happiness, out.hpType, out.level],
		['Water', true, 0, 0, 'Ice', 100],
	);
});

test('the validator keeps a gen 9 set\'s EVs, IVs and Tera Type outside Champions', () => {
	const out = validate({format: 'gen9ou', text: 'Gholdengo @ Choice Specs\nAbility: Good as Gold\nTera Type: Fairy\nEVs: 4 HP / 252 SpA / 252 Spe\nTimid Nature\nIVs: 0 Atk\n- Make It Rain\n- Shadow Ball'});
	assert.equal(out.problems, null);
	const [gholdengo] = out.team;
	assert.deepEqual(gholdengo.evs, sp(4, 0, 0, 252, 0, 252));
	assert.deepEqual(gholdengo.ivs, sp(31, 0, 31, 31, 31, 31));
	assert.deepEqual(gholdengo.stat_points, sp(0, 0, 0, 0, 0, 0));
	assert.equal(gholdengo.tera_type, 'Fairy');
	assert.equal(gholdengo.level, 100);
});

test('the validator fills a gen 2 set\'s DVs from its Hidden Power type', () => {
	// The validator's gen 1-2 rules: DVs for the Hidden Power type (Ice: Def DV 13), the HP DV
	// from the others' low bits (15).
	const out = validate({format: 'gen2ou', text: 'Snorlax @ Leftovers\nEVs: 252 HP / 252 Atk / 252 Def / 252 SpA / 252 SpD / 252 Spe\n- Body Slam\n- Hidden Power [Ice]\n- Rest\n- Curse'});
	assert.equal(out.problems, null);
	assert.deepEqual(out.team[0].ivs, sp(30, 30, 26, 30, 30, 30));
	assert.equal(out.team[0].hidden_power_type, 'Ice');
});
