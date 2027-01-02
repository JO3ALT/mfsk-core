unit LocalPorts;
{$mode objfpc}{$H+}
interface

{ Whether a program on this computer listens on the TCP port. }
function PortOpen(Port: Word): Boolean;

implementation
uses SysUtils, Sockets{$IFDEF WINDOWS}, Windows{$ELSE}, BaseUnix{$ENDIF};

{$IFDEF WINDOWS}
type
  TOwnerRow = packed record
    State, LocalAddr, LocalPort, RemoteAddr, RemotePort, Pid: DWORD;
  end;
  POwnerRow = ^TOwnerRow;

function GetExtendedTcpTable(Table: Pointer; var Size: DWORD; Order: BOOL;
  Family: ULONG; TableClass: Integer; Reserved: ULONG): DWORD; stdcall;
  external 'iphlpapi.dll';

function ListenerPid(Port: Word): DWORD;
const ListenersWithPid = 3;
var Table: array of Byte; Size, I: DWORD; Row: POwnerRow; Attempt: Integer;
begin
  Result := 0;
  Table := nil;
  Size := 16384;
  { The table can grow between calls. }
  for Attempt := 1 to 5 do
  begin
    SetLength(Table, Size);
    if GetExtendedTcpTable(@Table[0], Size, False, AF_INET, ListenersWithPid, 0) = 0 then
    begin
      Row := @Table[SizeOf(DWORD)];
      for I := 1 to PDWORD(@Table[0])^ do
      begin
        if ntohs(Word(Row^.LocalPort)) = Port then Exit(Row^.Pid);
        Inc(Row);
      end;
      Exit;
    end;
  end;
end;

function PortOpen(Port: Word): Boolean;
begin
  Result := ListenerPid(Port) <> 0;
end;
{$ELSE}
function PortOpen(Port: Word): Boolean;
var Socket: TSocket; Addr: TInetSockAddr;
begin
  Socket := fpSocket(AF_INET, SOCK_STREAM, 0);
  if Socket < 0 then Exit(False);
  FillChar(Addr, SizeOf(Addr), 0);
  Addr.sin_family := AF_INET;
  Addr.sin_port := htons(Port);
  Addr.sin_addr := StrToNetAddr('127.0.0.1');
  Result := fpConnect(Socket, @Addr, SizeOf(Addr)) = 0;
  fpClose(Socket);
end;
{$ENDIF}

end.
