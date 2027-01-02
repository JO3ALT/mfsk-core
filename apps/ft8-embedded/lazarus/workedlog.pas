unit WorkedLog;
{$mode objfpc}{$H+}
interface
uses Classes, SysUtils;

type
  TWorkedMark = (wmNone, wmNewOnBand, wmOtherBand);

  { The stations in the contact log. Today is by this computer's date. }
  TWorkedLog = class
  private
    LogPath: string;
    { CALL BAND of today, and of every day. }
    Calls, AllCalls: TStringList;
    LoadedSize: Int64;
    LoadedAge: LongInt;
    LoadedDay: TDateTime;
    Loaded: Boolean;
    procedure Load(Stream: TStream);
  public
    { ConfigPath is the server's settings file, which names the log. }
    constructor Create(const ConfigPath: string);
    destructor Destroy; override;
    { Read the log again if it has changed; True when the marks may differ. }
    function Refresh: Boolean;
    { wmNone without a log, or for a station worked on Band (such as 40m). }
    function Mark(const Call, Band: string): TWorkedMark;
    { The same for every day; wmNewOnBand also without a log. }
    function MarkEver(const Call, Band: string): TWorkedMark;
    { Lines of CALL band. }
    property Contacts: TStringList read AllCalls;
  end;

{ The station that sent a decoded message. }
function SenderCall(const MessageText: string): string;

implementation
uses DateUtils;

function IsCall(const Word: string): Boolean;
var Part: string; I: Integer; Digit: Boolean;
begin
  Result := False;
  for Part in Word.Split(['/']) do
  begin
    if (Length(Part) < 3) or not (Part[Length(Part)] in ['A'..'Z']) then Continue;
    Digit := False;
    for I := 1 to Length(Part) do
      if Part[I] in ['0'..'9'] then Digit := True
      else if not (Part[I] in ['A'..'Z']) then Exit(False);
    if Digit then Result := True;
  end;
end;

function SenderCall(const MessageText: string): string;
var Start, Finish, Number: Integer; Word: string; Calling: Boolean;
begin
  Result := '';
  Calling := False;
  Start := 1;
  for Number := 1 to 3 do
  begin
    Finish := Start;
    while (Finish <= Length(MessageText)) and (MessageText[Finish] <> ' ') do Inc(Finish);
    Word := Copy(MessageText, Start, Finish - Start);
    if Number = 1 then Calling := Word = 'CQ'
    else
    begin
      if Copy(Word, 1, 1) = '<' then Word := Copy(Word, 2, Length(Word) - 2);
      if IsCall(Word) then Exit(Word);
      { Only a CQ has a word before the callsign, such as NYP. }
      if not Calling then Exit('');
    end;
    Start := Finish + 1;
  end;
end;

constructor TWorkedLog.Create(const ConfigPath: string);
var Lines: TStringList; I: Integer;
begin
  inherited Create;
  Calls := TStringList.Create;
  Calls.Sorted := True;
  Calls.Duplicates := dupIgnore;
  AllCalls := TStringList.Create;
  AllCalls.Sorted := True;
  AllCalls.Duplicates := dupIgnore;
  if not FileExists(ConfigPath) then Exit;
  LogPath := 'qso.csv';
  Lines := TStringList.Create;
  try
    Lines.LoadFromFile(ConfigPath);
    for I := 0 to Lines.Count - 1 do
      if Copy(Trim(Lines[I]), 1, 4) = 'log=' then LogPath := Trim(Copy(Trim(Lines[I]), 5, MaxInt));
  finally
    Lines.Free;
  end;
  if (LogPath <> '') and (ExtractFileDrive(LogPath) = '') and not (LogPath[1] in ['/', '\']) then
    LogPath := ExtractFilePath(ConfigPath) + LogPath;
end;

destructor TWorkedLog.Destroy;
begin
  Calls.Free;
  AllCalls.Free;
  inherited Destroy;
end;

function TWorkedLog.Refresh: Boolean;
var Stream: TFileStream; Age: LongInt;
begin
  Result := False;
  if (LogPath = '') or not FileExists(LogPath) then Exit;
  try
    { The server keeps the log open. Windows then shows its size and time in the
      folder late, but always rightly through a handle. }
    Stream := TFileStream.Create(LogPath, fmOpenRead or fmShareDenyNone);
    try
      Age := FileGetDate(Stream.Handle);
      if Loaded and (Stream.Size = LoadedSize) and (Age = LoadedAge)
        and (LoadedDay = Date) then Exit;
      LoadedSize := Stream.Size;
      Load(Stream);
      LoadedAge := Age;
      LoadedDay := Date;
      Loaded := True;
      Result := True;
    finally
      Stream.Free;
    end;
  except
    { Try again next time. }
    on E: Exception do LoadedSize := -1;
  end;
end;

procedure TWorkedLog.Load(Stream: TStream);
var Lines: TStringList; Fields: TStringArray; I: Integer;
  First, Utc: Int64; Call: string;
begin
  First := DateTimeToUnix(Date, False);
  Lines := TStringList.Create;
  try
    Lines.LoadFromStream(Stream);
    Calls.Clear;
    AllCalls.Clear;
    for I := 1 to Lines.Count - 1 do
    begin
      Fields := Lines[I].Split([',']);
      if (Length(Fields) < 6) or not TryStrToInt64(Fields[0], Utc) then Continue;
      Call := StringReplace(Fields[1], '"', '', [rfReplaceAll]);
      AllCalls.Add(Call + ' ' + Fields[5]);
      if Utc >= First then Calls.Add(Call + ' ' + Fields[5]);
    end;
  finally
    Lines.Free;
  end;
end;

function MarkIn(List: TStringList; const Call, Band: string): TWorkedMark;
var Index: Integer;
begin
  if List.Find(Call + ' ' + Band, Index) then Exit(wmNone);
  { Find leaves Index where the entry would be; the call's others are around it. }
  if (Index < List.Count) and (Pos(Call + ' ', List[Index]) = 1)
    or (Index > 0) and (Pos(Call + ' ', List[Index - 1]) = 1) then Exit(wmOtherBand);
  Result := wmNewOnBand;
end;

function TWorkedLog.Mark(const Call, Band: string): TWorkedMark;
begin
  if not Loaded or (Call = '') then Exit(wmNone);
  Result := MarkIn(Calls, Call, Band);
end;

function TWorkedLog.MarkEver(const Call, Band: string): TWorkedMark;
begin
  if not Loaded or (Call = '') then Exit(wmNewOnBand);
  Result := MarkIn(AllCalls, Call, Band);
end;

end.
