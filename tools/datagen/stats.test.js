'use strict';
// Run with: node --test tools/datagen/*.test.js
const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('fs');
const {fixture, FIXTURE} = require('./stats');

test('engine-all\'s stats fixture matches a fresh run of the pinned Showdown', () => {
	assert.ok(
		fs.readFileSync(FIXTURE, 'utf8') === fixture(),
		'crates/engine-all/tests/stats_vs_showdown.json is stale: run node tools/datagen/stats.js'
	);
});
