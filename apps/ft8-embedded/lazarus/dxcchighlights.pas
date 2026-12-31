unit DxccHighlights;
{$mode objfpc}{$H+}

interface

uses Classes;

type
  TDxccMark = (dmNone, dmOwnCall, dmNewRow, dmNewTail);
  TDxccPrefixStatus = (psUnknown, psWorked, psNew, psAmbiguous);

  TDxccHighlights = class
  private
    Prefixes: TStringList;
    function PrefixStatus(const Call: string; MinLength: Integer = 1): TDxccPrefixStatus;
    function StationStatus(const Call: string): TDxccPrefixStatus;
  public
    constructor Create(const ReferencePath, WorkedPath: string);
    destructor Destroy; override;
    function Classify(const MessageText, OwnCall: string): TDxccMark;
  end;

implementation

uses SysUtils;

function NameKey(const Name: string): string;
var Text: string; Ch: Char;
begin
  Text := UpperCase(Name);
  Text := StringReplace(Text, '&', ' AND ', [rfReplaceAll]);
  Text := StringReplace(Text, 'ISLANDS', 'ISLAND', [rfReplaceAll]);
  Text := StringReplace(Text, ' IS.', ' ISLAND', [rfReplaceAll]);
  Text := StringReplace(Text, ' I.', ' ISLAND', [rfReplaceAll]);
  Text := StringReplace(Text, 'ST. ', 'SAINT ', [rfReplaceAll]);
  Result := '';
  for Ch in Text do
    if Ch in ['A'..'Z', '0'..'9'] then Result := Result + Ch;
end;

function CallText(const Text: string): string;
begin
  Result := UpperCase(Text);
  if (Length(Result) >= 2) and (Result[1] = '<') and (Result[Length(Result)] = '>') then
    Result := Copy(Result, 2, Length(Result) - 2);
end;

function LooksLikeCall(const Text: string): Boolean;
var Ch: Char; HasLetter, HasDigit: Boolean;
begin
  HasLetter := False;
  HasDigit := False;
  for Ch in Text do
  begin
    if not (Ch in ['A'..'Z', '0'..'9', '/']) then Exit(False);
    HasLetter := HasLetter or (Ch in ['A'..'Z']);
    HasDigit := HasDigit or (Ch in ['0'..'9']);
  end;
  Result := (Length(Text) >= 3) and HasLetter and HasDigit;
end;

constructor TDxccHighlights.Create(const ReferencePath, WorkedPath: string);
var
  Reference, Worked, Fields, Parts, Names: TStringList;
  Acquired: array[0..999] of Boolean;
  Line, Prefix, Token: string;
  Code, Index: Integer;
  Status: TDxccPrefixStatus;
begin
  inherited Create;
  Prefixes := TStringList.Create;
  Prefixes.Sorted := True;
  Prefixes.CaseSensitive := True;
  if not (FileExists(ReferencePath) and FileExists(WorkedPath)) then Exit;
  Reference := TStringList.Create;
  Worked := TStringList.Create;
  Fields := TStringList.Create;
  Parts := TStringList.Create;
  Names := TStringList.Create;
  try
    Reference.LoadFromFile(ReferencePath);
    Worked.LoadFromFile(WorkedPath);
    Fields.StrictDelimiter := True;
    Parts.StrictDelimiter := True;
    Names.Sorted := True;
    Names.Duplicates := dupIgnore;
    for Line in Reference do
    begin
      if (Line = '') or (Line[1] = '#') then Continue;
      Fields.Delimiter := #9;
      Fields.DelimitedText := Line;
      if Fields.Count <> 3 then Continue;
      Code := StrToIntDef(Fields[0], -1);
      if (Code < 0) or (Code > High(Acquired)) then Continue;
      Parts.Delimiter := '|';
      Parts.DelimitedText := Fields[1];
      for Prefix in Parts do Names.AddObject(NameKey(Prefix), TObject(PtrInt(Code)));
    end;
    FillChar(Acquired, SizeOf(Acquired), 0);
    Fields.Delimiter := ',';
    for Line in Worked do
    begin
      Fields.DelimitedText := Line;
      if Fields.Count < 2 then Continue;
      if Pos('(DELETED)', UpperCase(Fields[0])) > 0 then Continue;
      Index := Names.IndexOf(NameKey(Fields[0]));
      // If the reference cannot interpret the worked list, avoid false "new" marks.
      if Index < 0 then Exit;
      Acquired[PtrInt(Names.Objects[Index])] := True;
    end;
    Fields.Delimiter := #9;
    Parts.Delimiter := ',';
    for Line in Reference do
    begin
      if (Line = '') or (Line[1] = '#') then Continue;
      Fields.DelimitedText := Line;
      if Fields.Count <> 3 then Continue;
      Code := StrToIntDef(Fields[0], -1);
      if (Code < 0) or (Code > High(Acquired)) then Continue;
      if Acquired[Code] then Status := psWorked else Status := psNew;
      Parts.DelimitedText := Fields[2];
      for Token in Parts do
      begin
        Prefix := Trim(Token);
        if Prefix = '' then Continue;
        Index := Prefixes.IndexOf(Prefix);
        if Index < 0 then Prefixes.AddObject(Prefix, TObject(PtrInt(Ord(Status))))
        else if PtrInt(Prefixes.Objects[Index]) <> Ord(Status) then
          Prefixes.Objects[Index] := TObject(PtrInt(Ord(psAmbiguous)));
      end;
    end;
  finally
    Names.Free;
    Parts.Free;
    Fields.Free;
    Worked.Free;
    Reference.Free;
  end;
end;

destructor TDxccHighlights.Destroy;
begin
  Prefixes.Free;
  inherited Destroy;
end;

function TDxccHighlights.PrefixStatus(const Call: string;
  MinLength: Integer): TDxccPrefixStatus;
var N, Index: Integer;
begin
  for N := Length(Call) downto MinLength do
  begin
    Index := Prefixes.IndexOf(Copy(Call, 1, N));
    if Index >= 0 then Exit(TDxccPrefixStatus(PtrInt(Prefixes.Objects[Index])));
  end;
  Result := psUnknown;
end;

function TDxccHighlights.StationStatus(const Call: string): TDxccPrefixStatus;
var
  Base, Tail, First: string;
  Slash, LastSlash, Digit, Area: Integer;
begin
  Slash := Pos('/', Call);
  if Slash = 0 then Exit(PrefixStatus(Call));
  Result := PrefixStatus(Call, Slash + 1);
  if Result <> psUnknown then Exit;

  Base := Call;
  repeat
    LastSlash := LastDelimiter('/', Base);
    if LastSlash = 0 then Exit(PrefixStatus(Base));
    Tail := Copy(Base, LastSlash + 1, MaxInt);
    Base := Copy(Base, 1, LastSlash - 1);
    if (Tail = 'MM') or (Tail = 'AM') then Exit(psUnknown);
  until (Tail <> 'P') and (Tail <> 'M') and (Tail <> 'QRP') and (Tail <> 'QRPP');

  if (Length(Tail) = 1) and TryStrToInt(Tail, Area) then
  begin
    for Digit := Length(Base) downto 1 do
      if Base[Digit] in ['0'..'9'] then
      begin
        Base[Digit] := Tail[1];
        Break;
      end;
    Exit(PrefixStatus(Base));
  end;
  First := Copy(Base, 1, Pos('/', Base + '/') - 1);
  // In PREFIX/CALL, the trailing component is the complete home call.
  // Otherwise prefer the location after the slash, even if it is call-shaped.
  if not LooksLikeCall(Tail) or (Tail[Length(Tail)] in ['0'..'9'])
      or (LooksLikeCall(First) and not (First[Length(First)] in ['0'..'9'])) then
    Exit(PrefixStatus(Tail));
  Result := PrefixStatus(First);
end;

function TDxccHighlights.Classify(const MessageText, OwnCall: string): TDxccMark;
var
  Words: TStringList;
  First, Sender, Ending: string;
  I: Integer;
begin
  Result := dmNone;
  Words := TStringList.Create;
  try
    ExtractStrings([' ', #9], [], PChar(MessageText), Words);
    if Words.Count < 2 then Exit;
    First := CallText(Words[0]);
    if (OwnCall <> '') and (First = CallText(OwnCall)) then Exit(dmOwnCall);
    if Prefixes.Count = 0 then Exit;
    if First = 'CQ' then
    begin
      for I := 1 to Words.Count - 1 do
      begin
        Sender := CallText(Words[I]);
        if LooksLikeCall(Sender) then
        begin
          if StationStatus(Sender) = psNew then Result := dmNewRow;
          Exit;
        end;
      end;
    end
    else if LooksLikeCall(First) then
    begin
      Sender := CallText(Words[1]);
      if not LooksLikeCall(Sender) or (StationStatus(Sender) <> psNew) then Exit;
      Ending := UpperCase(Words[Words.Count - 1]);
      if (Ending = 'RR73') or (Ending = '73') then Result := dmNewRow
      else Result := dmNewTail;
    end;
  finally
    Words.Free;
  end;
end;

end.
