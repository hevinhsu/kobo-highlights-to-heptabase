import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mergePage } from './catalog.mjs';
test('merges pages without duplicating book identities', () => {
  assert.deepEqual(mergePage([{id:'a'}],{books:[{id:'a'},{id:'b'}],total:2},2),[{id:'a'},{id:'b'}]);
});
test('rejects changing totals and pagination loops', () => {
  assert.throws(()=>mergePage([{id:'a'}],{books:[{id:'a'}],total:2},2),/PAGINATION_LOOP/);
  assert.throws(()=>mergePage([],{books:[],total:3},2),/LIBRARY_CHANGED/);
});
