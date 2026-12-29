#!/usr/bin/env python3
"""Test hub on kaylee for the probe app.

Listens on UDP 47800 and TCP 47801 (devices keep a TCP link open with the probe's "hub" command).
It answers PINGs, logs PONGs, and forwards every new SIL to every other device it knows.
Control, from kaylee only: hub.py ctl ping|list|sil
"""
import asyncio
import socket
import sys
import time

UDP, TCP, CTL = 47800, 47801, 47802
links = {}       # device name -> TCP writer
udp_addrs = {}   # device name -> (host, port)
seen = set()
seq = 0
udp_transport = None


def stamp():
    t = time.time()
    return time.strftime('%H:%M:%S', time.localtime(t)) + ('%.3f' % (t % 1))[1:]


def log(*a):
    print(stamp(), *a, flush=True)


def now_ms():
    return int(time.time() * 1000)


def next_seq():
    global seq
    seq = (seq + 1) & 0xFFFF
    return seq


def forward(line, origin):
    for name, w in list(links.items()):
        if name != origin:
            w.write((line + '\n').encode())
            log('  forwarded to', name, 'by tcp')
    for name, addr in udp_addrs.items():
        if name != origin and name not in links:
            udp_transport.sendto(line.encode(), addr)
            log('  forwarded to', name, 'by udp', addr[0])


def handle(line, route, reply):
    a = line.split()
    if not a:
        return
    if a[0] == 'PING':
        reply(f'PONG kaylee {a[2]} {a[3]} {now_ms()} {a[1]}')
        log('PING from', a[1], '#' + a[2], 'via', route)
    elif a[0] == 'PONG' and len(a) > 5 and a[5] == 'kaylee':
        t = now_ms()
        t1, t2 = int(a[3]), int(a[4])
        log(f'PONG from {a[1]} #{a[2]} via {route} rtt={t - t1}ms '
            f'offset={t2 - (t1 + t) // 2}ms ({a[1]} minus kaylee)')
    elif a[0] == 'SIL':
        k = a[1] + ':' + a[2]
        first = k not in seen
        seen.add(k)
        log('SIL', k, 'via', route, f'{now_ms() - int(a[3])}ms after it was sent ({a[1]}\'s clock)',
            'FIRST' if first else '')
        if first:
            forward(line, a[1])
    else:
        log('msg via', route + ':', line)


class Udp(asyncio.DatagramProtocol):
    def connection_made(self, t):
        global udp_transport
        udp_transport = t

    def datagram_received(self, data, addr):
        line = data.decode(errors='replace').strip()
        a = line.split()
        if len(a) > 1 and a[0] in ('PING', 'SIL', 'PONG'):
            udp_addrs[a[1]] = addr
        handle(line, 'udp:' + addr[0], lambda r: udp_transport.sendto(r.encode(), addr))


async def tcp_client(reader, writer):
    peer = writer.get_extra_info('peername')[0]
    name = None
    try:
        while line := (await reader.readline()).decode(errors='replace').strip():
            if line.startswith('HELLO '):
                name = line.split()[1]
                links[name] = writer
                log('link up:', name, 'from', peer, line)
                continue
            handle(line, f'tcp:{name or peer}', lambda r: writer.write((r + '\n').encode()))
    except (ConnectionError, OSError) as e:
        log('link error', name, e)
    if name and links.get(name) is writer:
        del links[name]
    log('link down:', name or peer)


async def control(reader, writer):
    cmd = (await reader.readline()).decode().strip()
    if cmd == 'ping':
        for name, w in links.items():
            w.write(f'PING kaylee {next_seq()} {now_ms()}\n'.encode())
        out = f'pinged {list(links)}'
    elif cmd == 'list':
        out = f'links {list(links)} udp {udp_addrs}'
    elif cmd == 'sil':
        line = f'SIL kaylee {next_seq()} {now_ms()}'
        seen.add('kaylee:' + str(seq))
        forward(line, 'kaylee')
        out = 'sent ' + line
    else:
        out = 'commands: ping list sil'
    log('control:', out)
    writer.write((out + '\n').encode())
    await writer.drain()
    writer.close()


async def main():
    loop = asyncio.get_running_loop()
    await loop.create_datagram_endpoint(Udp, local_addr=('0.0.0.0', UDP))
    s1 = await asyncio.start_server(tcp_client, '0.0.0.0', TCP)
    s2 = await asyncio.start_server(control, '127.0.0.1', CTL)
    log(f'hub on udp {UDP}, tcp {TCP}, control 127.0.0.1:{CTL}')
    async with s1, s2:
        await asyncio.gather(s1.serve_forever(), s2.serve_forever())


if __name__ == '__main__':
    if len(sys.argv) > 2 and sys.argv[1] == 'ctl':
        with socket.create_connection(('127.0.0.1', CTL)) as c:
            c.sendall((sys.argv[2] + '\n').encode())
            print(c.recv(4096).decode().strip())
    else:
        asyncio.run(main())
