/* ENet sends its datagrams from one place (protocol.c). CMakeLists.txt builds protocol.c with
   enet_socket_send renamed to g2c_enet_socket_send, so they come here, and online co-op can send a
   guest's datagrams through the room server's one port instead (CoopNetRelaySend in
   coop_net.cpp). Without the override this is plain enet_socket_send. */
#include <enet/enet.h>

int (*g2c_enet_send_override)(ENetSocket, const ENetAddress*, const ENetBuffer*, size_t) = 0;

int g2c_enet_socket_send(ENetSocket socket, const ENetAddress* address, const ENetBuffer* buffers, size_t bufferCount) {
    if (g2c_enet_send_override) return g2c_enet_send_override(socket, address, buffers, bufferCount);
    return enet_socket_send(socket, address, buffers, bufferCount);
}
