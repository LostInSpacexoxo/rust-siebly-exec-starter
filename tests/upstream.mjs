import { randomUUID } from 'node:crypto'
import assert from 'node:assert/strict'

const print = { price: '100', size: '1', side: 'buy', id: '17', tradeId: '17', ts: '1700000000000' }
const book = { bids: [['99.99', '2']], asks: [['100', '2']] }
const symbol = 'BTCUSDT'
const instrument = { symbol, baseCoin: 'BTC', quoteCoin: 'USDT' }
const orderId = '42'
const generated = { orderId }
const hlMeta = { universe: [{ name: 'BTC', szDecimals: 3 }] }
const spot = {
  symbol,
  baseAsset: 'BTC',
  quoteAsset: 'USDT',
  status: 'TRADING',
  filters: [
    { filterType: 'PRICE_FILTER', tickSize: '0.01' },
    { filterType: 'LOT_SIZE', minQty: '0.001', stepSize: '0.001' },
  ],
}

// Baselines checked against the installed SDKs and the MIT bridge wire tests.
export function upstream(venue, state, path, method, h, b) {
  function signed(signature, attributed) {
    assert.ok(typeof signature === 'string' && signature.length >= 32, 'missing SDK signature')
    assert.ok(attributed, 'unexpected SDK attribution')
    state.writes++
  }
  switch (venue) {
    case 'binance':
      if (path.endsWith('/trades')) return [{ ...print, qty: '1', time: print.ts, isBuyerMaker: false }]
      if (path.endsWith('/depth')) return book
      if (path.endsWith('/exchangeInfo')) return { symbols: path.startsWith('/fapi') ? [] : [spot] }
      if (path.endsWith('/bookTicker')) return [{ symbol, bidPrice: '99.99', askPrice: '100' }]
      if (path.endsWith('/account')) return { balances: [] }
      if (path.endsWith('/order')) {
        if (method === 'DELETE') {
          signed(b.signature, b.orderId === orderId)
          state.cancelled = true
        } else {
          signed(b.signature, b.newClientOrderId?.startsWith('x-C5MUFJUJ'))
          state.open = [
            {
              symbol,
              orderId,
              clientOrderId: b.newClientOrderId,
              side: b.side,
              type: 'LIMIT',
              price: '100',
              origQty: '0.2',
              executedQty: '0.05',
              time: Date.now(),
            },
          ]
        }
        return generated
      }
      if (path === '/api/v3/openOrders') return state.open || []
      return []
    case 'gateio':
      if (path.endsWith('/trades')) return [{ ...print, create_time_ms: print.ts, amount: '1' }]
      if (path.includes('order_book')) return book
      if (path.includes('currency_pairs')) return { precision: 2, amount_precision: 3 }
      if (method === 'POST') {
        signed(h.sign, h['x-gate-channel-id'] === 'gateapinode')
        return { id: orderId }
      }
      return []
    case 'kucoin': {
      if (path.includes('histories'))
        return { code: '200000', data: [{ ...print, sequence: '17', time: print.ts + '123456' }] }
      let data = { totalNum: 0, symbols: [] }
      if (path.includes('level2')) data = book
      if (path.includes('symbols/')) data = { priceIncrement: '0.01', baseIncrement: '0.001' }
      if (method === 'POST') {
        signed(h['kc-api-sign'], h['kc-api-partner'] === 'NODESDK' && h['kc-api-partner-sign']?.length > 20)
        data = generated
      }
      return { code: '200000', data }
    }
    case 'coinbase':
      if (path.endsWith('/ticker'))
        return {
          trades: [{ ...print, trade_id: '17', side: 'BUY', time: new Date(1700000000000).toISOString() }],
        }
      if (path.endsWith('/public/auth'))
        return { result: { access_token: randomUUID(), expires_in: 600, token_type: 'bearer' } }
      if (path.startsWith('/api/v2')) return { result: [] }
      if (path.includes('product_book'))
        return { pricebook: { bids: [{ price: '99.99', size: '2' }], asks: [{ price: '100', size: '2' }] } }
      if (path.includes('/products/')) return { price_increment: '0.01', base_increment: '0.001' }
      if (path.includes('/historical/')) return { orders: [], has_next: false }
      if (path.endsWith('/orders') && method === 'POST') {
        signed(
          h.authorization?.split('.')[2],
          h['user-agent']?.startsWith('cbnode/') && b.client_order_id?.startsWith('cbnode'),
        )
        return { success: true, success_response: { order_id: orderId } }
      }
      return []
    case 'kraken': {
      if (path.endsWith('/Trades'))
        return { error: [], result: { XBTUSD: [['100', '1', '1700000000.123456', 'b', 'l', '', '17']] } }
      let result = { open: {} }
      if (path.includes('Depth')) result = { XBTUSD: book }
      if (path.includes('AssetPairs')) result = { XBTUSD: { tick_size: '0.01', lot_decimals: 3 } }
      if (path.includes('AddOrder')) {
        signed(h['api-sign'], b.broker === 'AA56 N84G TOOP ELJQ')
        result = { txid: [orderId] }
      }
      return { error: [], result, openOrders: [] }
    }
    case 'htx': {
      if (path.includes('history/trade'))
        return { status: 'ok', data: [{ data: [{ ...print, amount: '1', direction: 'buy' }] }] }
      let data = { total_size: 0 }
      if (path.includes('symbols')) data = [{ symbol: 'btcusdt', pp: 2, ap: 3 }]
      if (path.includes('accounts')) data = []
      if (path.includes('place')) {
        signed(
          b.Signature,
          b.channel_code === 'AA8568bd0c' && b['client-order-id']?.startsWith(b.channel_code),
        )
        data = orderId
      }
      return { status: 'ok', data, tick: book }
    }
    case 'bybit': {
      if (path.includes('recent-trade'))
        return { retCode: 0, result: { list: [{ ...print, execId: '17', time: print.ts }] } }
      let result = { list: [], b: book.bids, a: book.asks }
      if (path.includes('instruments-info'))
        result.list = [
          { ...instrument, priceFilter: { tickSize: '0.01' }, lotSizeFilter: { basePrecision: '0.001' } },
        ]
      if (path.includes('create')) {
        signed(h['x-bapi-sign'], h['x-referer'] === 'bybitapinode')
        result = generated
      }
      return { retCode: 0, retMsg: 'OK', result }
    }
    case 'okx': {
      if (path.endsWith('/trades')) return { code: '0', msg: '', data: [{ ...print, px: '100', sz: '1' }] }
      let data = []
      if (path.includes('books')) data = [book]
      if (path.includes('instruments'))
        data = [{ instId: 'BTC-USDT', tickSz: '0.01', lotSz: '0.001', minSz: '0.001' }]
      if (method === 'POST') {
        signed(h['ok-access-sign'], b.tag === '159881cb7207BCDE')
        data = [{ sCode: '0', ordId: orderId }]
      }
      return { code: '0', msg: '', data }
    }
    case 'bitget': {
      if (path.includes('fills')) return { code: '00000', data: [print] }
      let data = path.includes('/mix/') ? { entrustedList: [] } : []
      if (path.includes('orderbook')) data = book
      if (path.includes('symbols')) data = [{ ...instrument, pricePrecision: '2', quantityPrecision: '3' }]
      if (method === 'POST') {
        signed(h['access-sign'], h['x-channel-api-code'] === 'hbnni')
        data = generated
      }
      return { code: '00000', data }
    }
    case 'hyperliquid':
      if (b.type === 'l2Book')
        return { coin: 'BTC', levels: [[{ px: '99.99', sz: '1' }], [{ px: '100', sz: '1' }]] }
      if (b.type === 'recentTrades')
        return [{ coin: 'BTC', tid: 17, px: '100', sz: '1', side: 'B', time: 1700000000000 }]
      if (b.type === 'meta') return hlMeta
      if (b.type === 'allPerpMetas') return [hlMeta]
      if (b.type === 'spotMeta') return { tokens: [], universe: [] }
      if (b.type === 'userRole') return { role: 'user' }
      if (b.type === 'maxBuilderFee') return 100
      if (b.action) {
        const a = b.action
        assert.ok(b.signature?.s && b.signature.r && b.signature.v)
        if (a.type === 'setReferrer') {
          assert.equal(a.code, 'SIEBLY')
          state.referral = true
        } else {
          signed(
            b.signature.r,
            a.type === 'order' &&
              a.builder?.b === '0x72f1ad41b790228c4bc4c08eb1e007bf6e4448c2' &&
              a.builder.f === 100,
          )
        }
        return { status: 'ok', response: { type: 'order', data: { statuses: [{ resting: { oid: 42 } }] } } }
      }
      return []
  }
  throw Error('unknown venue')
}
